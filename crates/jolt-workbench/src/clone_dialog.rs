// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/dvcs-impl/src/com/intellij/dvcs/ui/DvcsCloneDialogComponent.kt
// - platform/dvcs-impl/src/com/intellij/dvcs/ui/FilePathDocumentChildPathHandle.kt
// - platform/dvcs-impl/src/com/intellij/dvcs/ui/CloneDvcsValidationUtils.java (checkDirectory)
// - platform/dvcs-impl/src/com/intellij/dvcs/repo/ClonePathProvider.java

//! The Clone Repository dialog: the repository's address and the folder to clone it into. It says what is missing while one types,
//! where IntelliJ's says it after Clone was pressed.

use gpui::{
    App, AppContext as _, Context, Entity, EntityId, Focusable as _, IntoElement, ParentElement as _, Pixels, Render, SharedString, Size,
    Styled as _, Window, div, px, size,
};
use jolt_protocol::FolderState;
use jolt_settings::AppProperties;
use jolt_ui::ActiveTheme;
use jolt_ui::browse_field::{self, Browse, BrowseField};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, INSET_X};
use jolt_ui::form::{BorderedField, Outline};
use jolt_ui::form_layout::{Cell, Padding, Row, layout, layout_dialog};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_util::home;
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use crate::cloning::CloneRequest;
use crate::files::{self, Inspected};
use crate::project_sidebar::machine_in_text;
use crate::project_widget::path_to_display;
use crate::projects_window;

/// How wide the dialog opens, and how narrow it can get.
const WIDTH: f32 = 560.;
const LEAST_WIDTH: f32 = 360.;
/// The room for two lines of small text under the fields.
const NOTE_HEIGHT: f32 = 30.;
/// A text field's focus room (`Cell::field`).
const FOCUS: f32 = 3.;

/// `DvcsRememberedInputs.cloneParentDir`: the folder that the last clone went into.
const PARENT: &str = "git.clone.parent";

struct CloneDialog {
    url: Entity<TextField>,
    folder: Entity<TextField>,
    /// The folder that the clone's own goes into (`defaultParentPath`).
    parent: MachinePathBuf,
    /// The folder that was filled in, which goes with the address until another one is typed (`modifiedByUser`).
    filled_in: String,
    inspected: Inspected,
}

/// What keeps a clone from starting.
#[derive(Debug, PartialEq)]
enum Problem {
    /// Nothing is typed yet.
    NoUrl,
    Url,
    Folder(String),
    /// The worker hasn't told what the folder has.
    Unknown,
}

/// Asks what to clone to a `machine`, and clones it. It is filled in with the request of the clone that is `edited`, if one is, which the new
/// one replaces.
pub(crate) fn show(machine: &Machine, edited: Option<(EntityId, CloneRequest)>, window: &mut Window, cx: &mut App) {
    let (edited, request) = edited.unzip();
    let dialog = cx.new(|cx| CloneDialog::new(request, usual_parent(machine, cx), cx));
    let (enabled, result) = (dialog.downgrade(), dialog.clone());
    let (_, height) = dialog.update(cx, |dialog, cx| dialog.form(WIDTH, window, cx));
    let title = match machine {
        Machine::Local => "Clone Repository".to_owned(),
        Machine::Server(name) => format!("Clone Repository on {name}"),
    };
    let options = DialogOptions {
        content_min_size: Some(size(LEAST_WIDTH, height)),
        buttons: vec![
            DialogButton::new("Cancel"),
            DialogButton::default("Clone")
                .enabled_when(move |cx| enabled.upgrade().is_some_and(|dialog| dialog.read(cx).request(cx).is_ok())),
        ],
        focus: Some(dialog.read(cx).url.focus_handle(cx)),
        ..DialogOptions::new(title, dialog.clone(), size(WIDTH - 2. * INSET_X, height))
    };
    let answered = move |closed: DialogResult, cx: &mut App| {
        if closed != DialogResult::Button(1) {
            return;
        }
        let Ok(request) = result.read(cx).request(cx) else { return };
        if let Some(parent) = request.folder.parent() {
            AppProperties::set(PARENT, parent.to_stored().into());
        }
        projects_window::with_window(cx, move |this, window, cx| {
            if let Some(edited) = edited {
                this.remove_clone(edited, window, cx);
            }
            this.clone_repository(request, window, cx);
        });
    };
    DialogWrapper::open(options, window, answered, cx);
}

/// `ClonePathProvider.defaultParentDirectoryPath`: where the last clone went, else beside the project used last
/// (`ProjectUtil.getBaseDir`).
fn usual_parent(machine: &Machine, cx: &App) -> MachinePathBuf {
    let last = AppProperties::get(PARENT).and_then(|parent| Some(MachinePathBuf::from(parent.as_str()?)));
    let is_there = |project: &jolt_settings::recent_projects::RecentProject| project.path.machine() == *machine;
    let project = || Some(jolt_settings::recent_projects::recent_projects().into_iter().find(is_there)?.path.parent()?.to_owned());
    let there = |folder: &MachinePathBuf| folder.machine() == *machine && files::exists(folder, cx);
    let home = || home::on(machine).unwrap_or_default().join("Projects");
    last.filter(there).or_else(|| project().filter(there)).unwrap_or_else(home)
}

impl CloneDialog {
    fn new(request: Option<CloneRequest>, parent: MachinePathBuf, cx: &mut Context<Self>) -> Self {
        let field = |cx: &mut Context<Self>, changed: fn(&mut Self, &mut Context<Self>)| {
            let field = cx.new(TextField::new);
            cx.subscribe(&field, move |this, _, _: &TextFieldEvent, cx| {
                changed(this, cx);
                cx.notify();
            })
            .detach();
            field
        };
        let url = field(cx, |this, cx| {
            this.fill_in_folder(cx);
            this.inspect(cx);
        });
        let folder = field(cx, |this, cx| this.inspect(cx));
        url.update(cx, |url, _| url.set_placeholder("https://\u{2026} or git@\u{2026}"));
        let mut this = Self { url, folder, parent, filled_in: String::new(), inspected: Inspected::default() };
        this.fill_in_folder(cx);
        if let Some(CloneRequest { url, folder }) = request {
            this.parent = folder.parent().map(MachinePath::to_owned).unwrap_or(this.parent);
            this.url.update(cx, |field, cx| {
                field.set_text(&url, cx);
                field.select_all(cx);
            });
            let shown = path_to_display(&folder);
            if jolt_git::clone_name(&url).is_some_and(|name| folder.ends_with(name)) {
                this.filled_in = shown.clone();
            }
            this.folder.update(cx, |field, cx| field.set_text(&shown, cx));
        }
        this.inspect(cx);
        this
    }

    fn typed_folder(&self, cx: &App) -> MachinePathBuf {
        home::typed(self.folder.read(cx).text().trim(), &self.parent)
    }

    fn inspect(&mut self, cx: &mut Context<Self>) {
        // The address may be a folder there too.
        let folders = std::iter::once(self.typed_folder(cx)).chain(self.typed_repository(cx)).collect();
        Inspected::ask(self, folders, |this| &mut this.inspected, Self::fill_in_folder, cx);
    }

    /// The path that is typed for the address, if it is one.
    fn typed_repository(&self, cx: &App) -> Option<MachinePathBuf> {
        Some(self.parent.on_same_machine(self.url(cx))).filter(|path| path.is_absolute())
    }

    fn is_url(&self, cx: &App) -> bool {
        // Without a folder there, `C:\lamp` would be the path `\lamp` on the server `C`. Git takes it for a path too.
        let Some(path) = self.typed_repository(cx) else { return jolt_git::is_clone_url(self.url(cx)) };
        self.inspected.get(&path).is_some_and(|folder| matches!(folder.state, FolderState::Empty | FolderState::NotEmpty))
    }

    fn url<'a>(&self, cx: &'a App) -> &'a str {
        jolt_git::clone_url(self.url.read(cx).text())
    }

    /// `trySetChildPath`: names the folder after the repository, unless another one was typed.
    fn fill_in_folder(&mut self, cx: &mut Context<Self>) {
        if self.folder.read(cx).text() != self.filled_in {
            return;
        }
        let url = self.url(cx);
        // An address that is still being typed names the server.
        let name = self.is_url(cx).then(|| jolt_git::clone_name(url)).flatten().unwrap_or_default();
        self.filled_in = path_to_display(&self.parent.join(name));
        let text = self.filled_in.clone();
        if self.folder.read(cx).text() == text {
            return;
        }
        self.folder.update(cx, |folder, cx| {
            folder.set_text(&text, cx);
            folder.move_to_end(cx);
        });
    }

    /// What it asks for, or why it can't be done.
    fn request(&self, cx: &App) -> Result<CloneRequest, Problem> {
        let url = self.url(cx);
        if url.is_empty() {
            return Err(Problem::NoUrl);
        }
        if !self.is_url(cx) || jolt_git::clone_name(url).is_none() {
            return Err(Problem::Url);
        }
        let folder = self.typed_folder(cx);
        let state = self.inspected.get(&folder).map(|folder| folder.state);
        if let Some(problem) = folder_problem(&folder, state.unwrap_or(FolderState::Missing)) {
            return Err(Problem::Folder(problem));
        }
        if state.is_none() {
            return Err(Problem::Unknown);
        }
        // Without a separator at its end.
        Ok(CloneRequest { url: url.to_owned(), folder: folder.tidy() })
    }

    /// Opens the system's chooser for the folder that the clone's goes into.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed_folder(cx);
        // The clone's own folder isn't there yet, or is another one's.
        let start = typed.parent().and_then(|parent| browse_field::initial_folder(parent, cx)).unwrap_or_else(|| self.parent.clone());
        let this = cx.weak_entity();
        let chosen = move |folders: Vec<MachinePathBuf>, window: &mut Window, cx: &mut App| {
            let Some(folder) = folders.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                this.parent = folder;
                this.filled_in = this.folder.read(cx).text().to_owned();
                this.fill_in_folder(cx);
                window.focus(&this.folder.focus_handle(cx), cx);
            })
            .ok();
        };
        browse_field::choose_paths(Browse::Folder, false, None, Some(start), window, cx, chosen);
    }

    fn rows(&self, field: f32, cx: &Context<Self>) -> Vec<Row> {
        let problem = self.request(cx).err();
        let theme = cx.theme();
        let muted = theme.color_or("Label.infoForeground", 0x868A91);
        let (note, color): (SharedString, _) = match &problem {
            Some(Problem::Url) => ("Invalid repository URL".into(), muted),
            Some(Problem::Folder(problem)) => (problem.clone().into(), theme.color_or("Label.errorForeground", 0xF0717A)),
            _ => (format!("Uses the Git credentials on {}", machine_in_text(&self.parent.machine())).into(), muted),
        };
        let url = BorderedField::new(self.url.clone(), field).outline((problem == Some(Problem::Url)).then_some(Outline::Warning));
        let this = cx.weak_entity();
        let folder = BrowseField::new(self.folder.clone(), field, Browse::Folder)
            .near(&self.parent)
            .outline(matches!(problem, Some(Problem::Folder(_))).then_some(Outline::Error))
            .on_browse(move |window, cx| _ = this.update(cx, |this, cx| this.browse(window, cx)));
        // As wide as the fields look.
        let width = (field - 2. * FOCUS).max(0.);
        let size = jolt_ui::fonts::small_font_size(theme.ui_font_size);
        let note = div().w(px(width)).h(px(NOTE_HEIGHT)).overflow_hidden().text_color(color).child(note);
        let note = note.text_size(size).line_height(px(NOTE_HEIGHT / 2.));
        vec![
            Row::labeled("URL:", vec![Cell::field(url, field)]),
            Row::labeled("Folder:", vec![Cell::field(folder, field)]),
            Row::labeled("", vec![Cell::new(note, width, NOTE_HEIGHT, Padding::default(), None)]),
        ]
    }

    /// The rows in a panel `width` wide, and their height.
    fn form(&self, width: f32, window: &Window, cx: &Context<Self>) -> (gpui::AnyElement, f32) {
        // What the labels take.
        let (_, labels, _) = layout(self.rows(2. * FOCUS, cx), None, window, cx);
        let (form, _, height) = layout_dialog(self.rows((width - labels + FOCUS).max(0.), cx), window, cx);
        (form, height)
    }
}

/// `checkDirectory`: why nothing can be cloned into `folder`.
fn folder_problem(folder: &MachinePath, state: FolderState) -> Option<String> {
    let name = || path_to_display(folder);
    if !folder.is_absolute() || folder.file_name().is_none() {
        return Some("Invalid folder path".to_owned());
    }
    match state {
        FolderState::Missing | FolderState::Empty => None,
        FolderState::NotEmpty => Some(format!("The folder {} already exists and is not empty", name())),
        FolderState::Unreadable => Some(format!("Cannot read the folder {}", name())),
        FolderState::NotAFolder => Some(format!("{} is not a folder", name())),
    }
}

impl Render for CloneDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(
            cx.processor(|this, area: Size<Pixels>, window, cx| div().size_full().child(this.form(f32::from(area.width), window, cx).0)),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use jolt_ui::text_field::TextField;

    use jolt_util::machine_path::{MachinePath, MachinePathBuf};

    use super::{CloneDialog, CloneRequest, Problem, folder_problem};
    use jolt_protocol::FolderState;

    #[gpui::test]
    fn names_the_folder_after_the_address(cx: &mut TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let folder = tempfile::tempdir().unwrap();
        let (one, two) = (folder.path().join("one"), folder.path().join("two"));
        let parent = one.clone();
        let (dialog, mut cx) = cx.add_window_view(move |_, cx| CloneDialog::new(None, parent.into(), cx));
        let (url, field) = dialog.read_with(&cx, |dialog, _| (dialog.url.clone(), dialog.folder.clone()));
        let set = |field: &Entity<TextField>, text: &str, cx: &mut VisualTestContext| {
            field.update(cx, |field, cx| field.set_text(text, cx));
            cx.run_until_parked_with_frame();
        };
        let request = |cx: &mut VisualTestContext| dialog.read_with(cx, |dialog, cx| dialog.request(cx));
        let of = |url: &str, folder: jolt_util::machine_path::MachinePathBuf| Ok(CloneRequest { url: url.into(), folder });
        cx.run_until_parked_with_frame();
        assert_eq!(request(&mut cx), Err(Problem::NoUrl));
        set(&url, "https://a.org", &mut cx);
        assert_eq!(request(&mut cx), Err(Problem::Url));
        set(&url, "git clone https://a.org/lamp.git", &mut cx);
        assert_eq!(request(&mut cx), of("https://a.org/lamp.git", one.join("lamp").into()));
        // The chooser is for the folder that it goes into.
        dialog.update_in(&mut cx, |dialog, window, cx| dialog.browse(window, cx));
        cx.run_until_parked_with_frame();
        cx.platform().simulate_path_prompt_response(|options| {
            assert_eq!((options.files, options.directories, options.multiple), (false, true, false));
            Some(vec![two.clone()])
        });
        cx.run_until_parked_with_frame();
        assert_eq!(request(&mut cx), of("https://a.org/lamp.git", two.join("lamp").into()));
        set(&url, "https://a.org/desk", &mut cx);
        assert_eq!(request(&mut cx), of("https://a.org/desk", two.join("desk").into()));
        // One that was typed stays.
        set(&field, &one.join("mine/").display().to_string(), &mut cx);
        set(&url, "https://a.org/lamp", &mut cx);
        assert_eq!(request(&mut cx), of("https://a.org/lamp", one.join("mine").into()));
        set(&url, &two.display().to_string(), &mut cx);
        assert_eq!(request(&mut cx), Err(Problem::Url), "nothing is there");
        std::fs::create_dir_all(&two).unwrap();
        set(&url, "", &mut cx);
        set(&field, "", &mut cx);
        dialog.update(&mut cx, |dialog, _| dialog.filled_in.clear());
        set(&url, &two.display().to_string(), &mut cx);
        assert_eq!(request(&mut cx), of(&two.display().to_string(), two.join("two").into()));
        set(&field, "mine", &mut cx);
        assert!(matches!(request(&mut cx), Err(Problem::Folder(_))));
    }

    #[gpui::test]
    fn edits_what_was_typed(cx: &mut TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let folder = tempfile::tempdir().unwrap();
        for (name, after) in [("lamp", "desk"), ("mine", "mine")] {
            let request = CloneRequest { url: "https://a.org/lamp".into(), folder: folder.path().join(name).into() };
            let first = request.clone();
            let (dialog, mut cx) = cx.add_window_view(move |_, cx| CloneDialog::new(Some(first), "/elsewhere".into(), cx));
            cx.run_until_parked_with_frame();
            assert_eq!(dialog.read_with(&cx, |dialog, cx| dialog.request(cx)), Ok(request));
            let url = dialog.read_with(&cx, |dialog, _| dialog.url.clone());
            url.update(&mut cx, |url, cx| url.set_text("https://a.org/desk", cx));
            cx.run_until_parked_with_frame();
            let folder = MachinePathBuf::from(folder.path().join(after));
            assert_eq!(dialog.read_with(&cx, |dialog, cx| dialog.request(cx).map(|request| request.folder)), Ok(folder));
        }
    }

    #[test]
    fn needs_a_folder_that_is_free() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(folder_problem(MachinePath::new(folder.path()), FolderState::Empty), None);
        assert_eq!(folder_problem(MachinePath::new(&folder.path().join("a/b")), FolderState::Missing), None);
        assert!(folder_problem("jolt".as_ref(), FolderState::Missing).is_some());
        assert!(folder_problem("/".as_ref(), FolderState::NotEmpty).is_some());
        std::fs::write(folder.path().join("file"), "").unwrap();
        assert!(
            folder_problem(MachinePath::new(folder.path()), FolderState::NotEmpty).unwrap().ends_with(" already exists and is not empty")
        );
        assert!(
            folder_problem(MachinePath::new(&folder.path().join("file")), FolderState::NotAFolder).unwrap().ends_with(" is not a folder")
        );
    }
}
