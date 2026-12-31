// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/ui/TextFieldWithBrowseButton.java
// - platform/platform-api/src/com/intellij/openapi/ui/ComponentWithBrowseButton.java
// - platform/platform-api/src/com/intellij/openapi/ui/BrowseFolderRunnable.java

//! A text field for a path, with a button in it that opens the system's chooser (`TextFieldWithBrowseButton`), completed as it
//! is typed.

use std::path::Path;

use gpui::{App, Entity, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, RenderOnce, SharedString, Window, div};
use jolt_util::home;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::field_extensions::Extension;
use crate::form::{BorderedField, Outline};
use crate::help_tooltip::HelpTooltip;
use crate::path_completion::{PathCompletion, expand_user_home};
use crate::popup_menu::ActionTexts;
use crate::text_field::TextField;
use crate::{answers, files};

/// What the chooser lets choose (`FileChooserDescriptor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Browse {
    File,
    Folder,
    /// A file or a folder; where the system's chooser can't have both, a file.
    Any,
}

pub type Chosen = Box<dyn FnOnce(Vec<MachinePathBuf>, &mut Window, &mut App)>;

/// Chooses a folder of a server, at first the one given. The system's chooser only has this computer's.
#[derive(Clone, Copy)]
pub struct ServerChooser(pub fn(MachinePathBuf, &mut Window, &mut App, Chosen));

impl gpui::Global for ServerChooser {}

/// Opens the system's chooser for one path, or for `several`, in `directory` or else in the folder that the system chooses;
/// `chosen` gets them, or none if it is cancelled. For a directory on a server it is [`ServerChooser`], which has folders only.
pub fn choose_paths(
    what: Browse,
    several: bool,
    prompt: Option<SharedString>,
    directory: Option<MachinePathBuf>,
    window: &mut Window,
    cx: &mut App,
    chosen: impl FnOnce(Vec<MachinePathBuf>, &mut Window, &mut App) + 'static,
) {
    if let Some(directory) = directory.as_ref().filter(|directory| directory.as_local().is_none()) {
        if let Some(chooser) = cx.try_global::<ServerChooser>().copied() {
            chooser.0(directory.clone(), window, cx, Box::new(chosen));
        }
        return;
    }
    let folder = what == Browse::Folder || what == Browse::Any && cx.can_select_mixed_files_and_dirs();
    let directory = directory.and_then(|directory| directory.as_local().map(Into::into));
    let options = gpui::PathPromptOptions { files: what != Browse::Folder, directories: folder, multiple: several, prompt, directory };
    let paths = cx.prompt_for_paths(options);
    window
        .spawn(cx, async move |cx| {
            let paths = paths.await.ok().and_then(Result::ok).flatten().unwrap_or_default();
            cx.update(|window, cx| chosen(paths.into_iter().map(Into::into).collect(), window, cx)).ok();
        })
        .detach();
}

/// Opens the system's chooser for a file to save as (`FileSaverDialog`), at first the one in `field`, else in `folder`, and puts
/// the path chosen into the field.
pub fn choose_new_path(field: &Entity<TextField>, folder: &MachinePath, window: &mut Window, cx: &mut App) {
    let path = home::typed(field.read(cx).text().trim(), folder);
    let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(folder);
    let name = path.file_name().map(|name| name.to_string_lossy());
    if folder.as_local().is_none() {
        let (name, field) = (name.map(String::from).unwrap_or_default(), field.clone());
        let chosen = move |folders: Vec<MachinePathBuf>, _: &mut Window, cx: &mut App| {
            let Some(folder) = folders.first() else { return };
            field.update(cx, |field, cx| field.set_text(&folder.join(&name).display().to_string(), cx));
        };
        return choose_paths(Browse::Folder, false, None, Some(folder.to_owned()), window, cx, chosen);
    }
    let chosen = cx.prompt_for_new_path(folder.as_local().unwrap_or(Path::new("")), name.as_deref());
    let field = field.downgrade();
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            field.update(cx, |field, cx| field.set_text(&path.display().to_string(), cx)).ok();
        })
        .detach();
}

/// Where a chooser starts to have `path` chosen (`BrowseFolderRunnable.getInitialFile`): there if it is a folder, else in the
/// closest one above it that there is.
pub fn initial_folder(path: &MachinePath, cx: &App) -> Option<MachinePathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let around = answers::in_time(files::get(cx).around(path.to_owned()), cx).ok()?;
    around.closest_folder().map(MachinePath::to_owned)
}

/// `BrowseFolderRunnable`: opens the chooser for the machine of `near`, with `prompt` on its button, and puts the path chosen into
/// `field`; `then` runs after that.
pub fn browse(
    field: &Entity<TextField>,
    what: Browse,
    prompt: Option<SharedString>,
    near: &MachinePath,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    let directory = initial_folder(&home::typed(field.read(cx).text().trim(), near), cx);
    let directory = directory.or_else(|| near.as_local().is_none().then(|| near.to_owned()));
    let field = field.clone();
    let chosen = move |paths: Vec<MachinePathBuf>, window: &mut Window, cx: &mut App| {
        let Some(path) = paths.into_iter().next() else { return };
        field.update(cx, |field, cx| {
            field.set_text(&path.display().to_string(), cx);
            field.move_to_end(cx);
        });
        then(window, cx);
    };
    choose_paths(what, false, prompt, directory, window, cx, chosen);
}

/// The path in the field of a [`BrowseField`], where `~` is the user's home (`TextFieldWithBrowseButton.getText`).
pub fn path(field: &Entity<TextField>, cx: &App) -> String {
    expand_user_home(field.read(cx).text())
}

/// The browse button's shortcut (`ComponentWithBrowseButton`), as its tooltip shows it.
pub(crate) fn shortcut_text() -> String {
    crate::keymap_text::shortcut_text(&[(false, false, true, false, "enter")])
}

/// Whether a key is the browse button's shortcut.
pub(crate) fn is_shortcut(event: &KeyDownEvent) -> bool {
    event.keystroke.key == "enter" && event.keystroke.modifiers == gpui::Modifiers::shift()
}

/// The button after a field's text, which runs `choose`; a disabled one has nothing to run.
pub(crate) fn button(choose: Option<impl Fn(&mut Window, &mut App) + 'static>, cx: &App) -> Extension {
    // `ComponentWithBrowseButton.getTooltip`.
    let text = ActionTexts::message("messages.UIBundle", "component.with.browse.button.browse.button.tooltip.text", &[], cx);
    let tooltip = HelpTooltip::new(format!("{} ({})", text.unwrap_or_else(|| "Browse\u{2026}".into()), shortcut_text()));
    Extension::browse(tooltip, choose)
}

type Chooser = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct BrowseField {
    field: Entity<TextField>,
    width: f32,
    what: Browse,
    choose: Option<Chooser>,
    outline: Option<Outline>,
    near: MachinePathBuf,
}

impl BrowseField {
    pub fn new(field: Entity<TextField>, width: f32, what: Browse) -> Self {
        Self { field, width, what, choose: None, outline: None, near: MachinePathBuf::default() }
    }

    /// What the button does (`addActionListener`) instead of opening a chooser of what there is.
    pub fn on_browse(mut self, choose: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.choose = Some(std::rc::Rc::new(choose));
        self
    }

    /// The paths are on the machine of this one, instead of this computer.
    pub fn near(mut self, near: &MachinePath) -> Self {
        self.near = near.to_owned();
        self
    }

    /// The state of the field's validation.
    pub fn outline(mut self, outline: Option<Outline>) -> Self {
        self.outline = outline;
        self
    }
}

impl RenderOnce for BrowseField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // `installPathCompletion`, which lasts as long as the field shows.
        let (field, id) = (self.field.clone(), ("path-completion", self.field.entity_id()));
        window.use_keyed_state(id, cx, |window, cx| PathCompletion::new(field, self.what, true, self.near.clone(), window, cx));
        let enabled = self.field.read(cx).is_enabled();
        let (field, what) = (self.field.clone(), self.what);
        let (own, near) = (self.choose, self.near);
        let choose = move |window: &mut Window, cx: &mut App| match &own {
            Some(choose) => choose(window, cx),
            None => browse(&field, what, None, &near, window, cx, |_, _| {}),
        };
        let button = button(enabled.then(|| choose.clone()), cx);
        let field = BorderedField::new(self.field, self.width).outline(self.outline).with_extension(button);
        div()
            .capture_key_down(move |event, window, cx| {
                if enabled && is_shortcut(event) {
                    choose(window, cx);
                    cx.stop_propagation();
                }
            })
            .child(field)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Context, Focusable as _, Modifiers, Render, TestAppContext, VisualTestContext, point, px};

    use super::*;
    use crate::form::{FIELD_INSETS, field_height};

    const WIDTH: f32 = 200.;

    struct Fields([Entity<TextField>; 2]);

    impl Render for Fields {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let [file, folder] = self.0.clone();
            div().child(BrowseField::new(file, WIDTH, Browse::File)).child(BrowseField::new(folder, WIDTH, Browse::Folder))
        }
    }

    /// A field for a new file, whose button opens a chooser of its own, in `folder` while the field is empty.
    struct NewFile {
        field: Entity<TextField>,
        folder: MachinePathBuf,
    }

    impl Render for NewFile {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (field, folder) = (self.field.clone(), self.folder.clone());
            let choose = move |window: &mut Window, cx: &mut App| choose_new_path(&field, &folder, window, cx);
            BrowseField::new(self.field.clone(), WIDTH, Browse::Any).on_browse(choose)
        }
    }

    #[gpui::test]
    fn the_button_opens_the_save_chooser(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (view, mut cx) = cx.add_window_view(|_, cx| NewFile { field: cx.new(TextField::new), folder: "/project".into() });
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let height = cx.update(|_, cx| field_height(cx));
        let mut choose = |answer: Option<&str>| {
            cx.simulate_click(point(px(WIDTH - FIELD_INSETS - 6. - 10.), px(height / 2.)), Modifiers::default());
            cx.run_until_parked_with_frame();
            assert!(!cx.platform().did_prompt_for_paths());
            let answer = answer.map(std::path::PathBuf::from);
            let mut opened = None;
            cx.platform().simulate_new_path_selection(|folder| {
                opened = Some(folder.to_path_buf());
                answer
            });
            cx.run_until_parked_with_frame();
            (opened.unwrap(), view.read_with(cx, |view, cx| view.field.read(cx).text().to_owned()))
        };
        assert_eq!(choose(Some("/patches/a.patch")), ("/project".into(), "/patches/a.patch".to_owned()));
        // It starts at the file the field has, and leaves that if nothing is chosen.
        assert_eq!(choose(None), ("/patches".into(), "/patches/a.patch".to_owned()));
    }

    fn texts(fields: &Entity<Fields>, cx: &mut VisualTestContext) -> [String; 2] {
        fields.read_with(cx, |fields, cx| fields.0.each_ref().map(|field| field.read(cx).text().to_owned()))
    }

    /// Answers the chooser that opened, checking what it lets choose, with `path`.
    fn choose(path: &str, folder: bool, cx: &mut VisualTestContext) {
        cx.run_until_parked_with_frame();
        assert!(cx.platform().did_prompt_for_paths(), "no chooser opened for {path}");
        cx.platform().simulate_path_prompt_response(|options| {
            assert_eq!((options.files, options.directories, options.multiple), (!folder, folder, false));
            Some(vec![path.into()])
        });
        cx.run_until_parked_with_frame();
        assert!(!cx.platform().did_prompt_for_paths(), "another chooser opened");
    }

    /// A key presses a button as it comes up.
    fn press_space(cx: &mut VisualTestContext) {
        cx.run_until_parked_with_frame();
        let keystroke = gpui::Keystroke::parse("space").expect("a key");
        cx.simulate_event(gpui::KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false });
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
    }

    #[gpui::test]
    fn the_button_opens_the_chooser(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (fields, mut cx) = cx.add_window_view(|_, cx| Fields(std::array::from_fn(|_| cx.new(TextField::new))));
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let height = cx.update(|_, cx| field_height(cx));
        // The margin at the right and half of the button.
        let button = |row: f32| point(px(WIDTH - FIELD_INSETS - 6. - 10.), px(height * (row + 0.5)));

        cx.simulate_click(button(0.), Modifiers::default());
        choose("/bin/git", false, cx);
        cx.simulate_click(button(1.), Modifiers::default());
        choose("/home", true, cx);
        assert_eq!(texts(&fields, cx), ["/bin/git", "/home"]);
        // A click leaves the focus on the button.
        press_space(cx);
        choose("/usr", true, cx);
        assert_eq!(texts(&fields, cx), ["/bin/git", "/usr"]);

        // The text takes the focus and opens nothing; the shortcut does.
        cx.simulate_click(point(px(20.), px(height / 2.)), Modifiers::default());
        cx.run_until_parked_with_frame();
        assert!(!cx.platform().did_prompt_for_paths());
        cx.simulate_keystrokes("shift-enter");
        choose("/bin/sh", false, cx);

        // Tab goes on to the button, which Space presses, and from there to the next field.
        let first = fields.read_with(cx, |fields, _| fields.0[0].clone());
        cx.update(|window, cx| {
            assert!(first.focus_handle(cx).is_focused(window));
            window.focus_next(cx);
            assert!(!first.focus_handle(cx).is_focused(window));
        });
        press_space(cx);
        choose("/bin/ls", false, cx);
        assert_eq!(texts(&fields, cx), ["/bin/ls", "/usr"]);
        let second = fields.read_with(cx, |fields, _| fields.0[1].clone());
        cx.update(|window, cx| {
            window.focus_next(cx);
            assert!(second.focus_handle(cx).is_focused(window));
        });

        // Code Completion's shortcut lists what goes on with the path, files too, and Enter takes the one selected.
        let folder = tempfile::tempdir().expect("a folder");
        std::fs::write(folder.path().join("git-tool"), "").expect("a file");
        let folder = dunce::canonicalize(folder.path()).expect("its path");
        cx.update(|_, cx| {
            cx.set_global(crate::popup_menu::ActionKeystrokes(std::rc::Rc::new(|id| match id {
                "CodeCompletion" => vec!["ctrl-space".into()],
                _ => Vec::new(),
            })));
        });
        first.update(cx, |field, cx| {
            field.set_text(&folder.join("git").display().to_string(), cx);
            field.move_to_end(cx);
        });
        cx.update(|window, cx| window.focus(&first.focus_handle(cx), cx));
        cx.simulate_keystrokes("ctrl-space");
        cx.advance_clock(std::time::Duration::from_millis(250));
        cx.run_until_parked_with_frame();
        cx.simulate_keystrokes("enter");
        assert_eq!(texts(&fields, cx)[0], folder.join("git-tool").display().to_string());

        // The chooser starts in the folder of the field's path, or in the closest one above it.
        for path in ["git-tool", "missing/folder", ""] {
            first.update(cx, |field, cx| field.set_text(&folder.join(path).display().to_string(), cx));
            cx.simulate_click(button(0.), Modifiers::default());
            cx.platform().simulate_path_prompt_response(|options| {
                assert_eq!(options.directory.as_ref(), Some(&folder), "for {path}");
                None
            });
        }
        cx.update(|_, cx| assert_eq!(["", "src"].map(|path| initial_folder(path.as_ref(), cx)), [None, None]));

        // A disabled field's button does nothing.
        first.update(cx, |field, cx| field.set_enabled(false, cx));
        cx.run_until_parked_with_frame();
        cx.simulate_click(button(0.), Modifiers::default());
        cx.run_until_parked_with_frame();
        assert!(!cx.platform().did_prompt_for_paths());
    }
}
