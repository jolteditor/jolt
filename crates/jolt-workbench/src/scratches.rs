// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/scratch/LRUPopupBuilder.java
// - platform/lang-impl/src/com/intellij/ide/scratch/ScratchLanguageUtil.java
// - platform/lang-impl/src/com/intellij/ide/scratch/ScratchFileCreator.java
// - platform/lang-impl/src/com/intellij/ide/scratch/ChangeLanguageAction.java
// - platform/scratch/src/com/intellij/ide/scratch/ScratchChangeLanguageAction.java
// - platform/scratch/src/com/intellij/ide/scratch/ScratchFileActions.java

//! Scratch files: their names and languages, and the popup that asks for one.

use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{App, AppContext as _, Entity, SharedString, Window};
use jolt_settings::ProjectProperties;
use jolt_ui::ActiveTheme as _;
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListStyle};
use jolt_ui::text_metrics::{FontMetrics, java_string_width};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::file_type::{self, FileType};
use crate::main_menu::message;
use crate::project_files::{self, Entry};
use crate::project_view::scratch_dir;
use crate::workers::{self, ProjectWorker};

/// `ScratchChangeLanguageAction`.
pub(crate) const CHANGE_LANGUAGE: &str = "Scratch.ChangeLanguage";
/// `ScratchFileActions.ShowFilesPopupAction`.
pub(crate) const SHOW_FILES: &str = "Scratch.ShowFilesPopup";
/// `ScratchFileActions.NewBufferAction`.
pub(crate) const NEW_BUFFER: &str = "NewScratchBuffer";
const LANG_BUNDLE: &str = "messages.LangBundle";

/// What the popup chooses for the language of the selected text (`withExtraTopValue`).
const FROM_SELECTION: &str = "$selection";
/// `LRUPopupBuilder.MAX_VISIBLE_SIZE` and `LRU_ITEMS`.
const MAX_VISIBLE_SIZE: usize = 20;
const LRU_ITEMS: usize = 4;
/// `tweakSizeToPreferred`: what the popup is wider than a label with its longest name in letters `a`.
const EXTRA_WIDTH: f32 = 20.;
/// `EmptyIcon.ICON_16`, and `JLabel`'s gap between the icon and the text.
const LABEL_ICON: f32 = 16.;
const LABEL_ICON_GAP: f32 = 4.;

/// Whether a file is in the Scratches folder (`ScratchUtil.isInScratchesRoot`).
pub(crate) fn is_scratch(path: &MachinePath) -> bool {
    scratch_dir().is_some_and(|scratches| path != scratches && path.starts_with(scratches))
}

/// The name of the scratch files' folder where that opens as a project does. Jolt's own.
pub(crate) const PLACE: &str = "Scratch";
/// `AllIcons.Scope.Scratches`.
pub(crate) const PLACE_ICON: &str = "expui/fileTypes/scratches.svg";

/// The scratch files' folder, which is there from now on.
pub(crate) fn place() -> Option<MachinePathBuf> {
    let folder = scratch_dir()?;
    if let Err(error) = std::fs::create_dir_all(folder.as_local()?) {
        log::error!("cannot create {}: {error}", folder.display());
    }
    Some(folder)
}

/// The text of the action that makes a scratch file, where nothing tells that it is about new ones.
pub(crate) fn new_file_text(cx: &App) -> SharedString {
    message("messages.ActionsBundle", "action.NewScratchFile.text.with.new", &[], cx).into()
}

/// Whether what is open at `root` is the scratch files' folder.
pub(crate) fn is_place(root: &MachinePath) -> bool {
    scratch_dir().is_some_and(|scratches| root == scratches)
}

/// `getLanguageItems`: the types that a new file can have, by name.
fn languages() -> Vec<&'static FileType> {
    let mut languages: Vec<_> = file_type::all().into_iter().filter(|file_type| file_type.default_extension().is_some()).collect();
    languages.retain(|file_type| !file_type.is_binary());
    languages.sort_by(|a, b| jolt_ui::strings::natural_compare(a.language_name(), b.language_name()));
    languages
}

/// The names of the types in the popup's upper part: those used last, and plain text, at the bottom of them if it isn't one
/// (`withPinnedId`).
fn recent_names(mut used: Vec<String>) -> Vec<String> {
    let pinned = file_type::PLAIN_TEXT.name;
    if !used.iter().any(|name| name == pinned) {
        used.truncate(LRU_ITEMS - 1);
        used.push(pinned.to_owned());
    }
    used
}

/// `storeLRUItems`.
fn with_used(used: Vec<String>, name: &str) -> Vec<String> {
    let mut names = vec![name.to_owned()];
    names.extend(used.into_iter().filter(|used| used != name));
    names.truncate(LRU_ITEMS);
    names
}

/// `getLRUKey`.
fn used_key(title: &str) -> String {
    format!("LRUPopupBuilder/{title}")
}

fn used_names(root: &MachinePath, title: &str) -> Vec<String> {
    let saved = ProjectProperties::get(root, &used_key(title)).unwrap_or_default();
    saved.as_array().into_iter().flatten().filter_map(|name| Some(name.as_str()?.to_owned())).collect()
}

/// What is chosen in the popup of languages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chosen {
    /// The selected text's.
    FromSelection,
    Language(&'static FileType),
}

/// Notes a choice by its `id`, and tells what it is (`onChosen`).
pub(crate) fn chosen(id: &str, title: &str, root: &MachinePath) -> Option<Chosen> {
    if id == FROM_SELECTION {
        return Some(Chosen::FromSelection);
    }
    let language = languages().into_iter().find(|language| language.name == id)?;
    ProjectProperties::set(root, &used_key(title), with_used(used_names(root, title), id).into());
    Some(Chosen::Language(language))
}

/// `buildLanguagesPopup`: the languages last used under this title, then all others. With `selection`, the selected text's comes
/// before them.
pub(crate) fn languages_popup(
    title: SharedString,
    selection: Option<&'static FileType>,
    root: &MachinePath,
    window: &Window,
    cx: &mut App,
) -> Entity<ListPopup> {
    let item = |language: &FileType| {
        ListItem::new(language.name, language.language_name())
            .icon(crate::file_type::icon_of(language))
            .indexed(language.default_extension().unwrap_or_default())
    };
    let recent = recent_names(used_names(root, &title));
    let place = |language: &FileType| recent.iter().position(|name| name == language.name);
    let (mut used, others): (Vec<_>, Vec<_>) = languages().into_iter().partition(|language| place(language).is_some());
    used.sort_by_key(|language| place(language));
    let mut entries = Vec::new();
    if let Some(selection) = selection {
        let text = message(LANG_BUNDLE, "scratch.file.action.new.from.selection", &[selection.display_name], cx);
        entries.push(ListEntry::Item(ListItem::new(FROM_SELECTION, text)));
    }
    entries.extend(used.into_iter().map(|language| ListEntry::Item(item(language))));
    entries.push(ListEntry::Separator);
    entries.extend(others.into_iter().map(|language| ListEntry::Item(item(language))));
    let style = ListStyle { speed_search: true, size: size_of(&entries, window, cx), ..ListStyle::default() };
    cx.new(|cx| ListPopup::new(Some(title), entries, cx).with_style(style))
}

/// `tweakSizeToPreferred`: a long list's popup is as large as so many labels.
fn size_of(entries: &[ListEntry], window: &Window, cx: &App) -> Option<gpui::Size<f32>> {
    let texts = entries.iter().filter_map(|entry| match entry {
        ListEntry::Item(item) => Some(&item.text),
        _ => None,
    });
    let lengths: Vec<_> = texts.map(|text| text.encode_utf16().count()).collect();
    if lengths.len() <= MAX_VISIBLE_SIZE {
        return None;
    }
    let theme = cx.theme();
    let widest = "a".repeat(lengths.into_iter().max().unwrap_or_default());
    let text = java_string_width(&widest, &jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window);
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    let height = LABEL_ICON.max(metrics.height as f32);
    Some(gpui::size(LABEL_ICON + LABEL_ICON_GAP + f32::from(text) + EXTRA_WIDTH, height * MAX_VISIBLE_SIZE as f32))
}

/// The language of a scratch file made of text selected in a file (`initLanguageFromCaret`, `getFileTypeFromName`): plain text for
/// one without an extension or of an unknown type.
pub(crate) fn language_of_selection(path: &MachinePath) -> &'static FileType {
    let has_extension = path.file_name().is_some_and(|name| name.to_string_lossy().contains('.'));
    let file_type = file_type::of_file(path);
    if has_extension && !file_type.is_binary() && file_type.default_extension().is_some() { file_type } else { &file_type::PLAIN_TEXT }
}

/// The folder a scratch file made in `folder` goes to: that one if it is one of scratch files (`doCreateNewScratch`).
pub(crate) fn folder_for(folder: Option<&MachinePath>) -> Option<MachinePathBuf> {
    let scratches = scratch_dir()?;
    Some(folder.filter(|folder| folder.starts_with(&scratches)).map_or(scratches, MachinePath::to_path_buf))
}

/// `getNextAvailableName`: `name` with `extension`, and a number where one of the folder's `files` has that name,
/// whatever its extension.
pub(crate) fn next_available(folder: &MachinePath, name: &str, extension: &str, files: &[Entry]) -> MachinePathBuf {
    let mut taken = std::collections::HashSet::new();
    for file in files.iter().filter(|entry| !entry.is_folder) {
        let stem = file.path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
        let Some(rest) = stem.strip_prefix(&name.to_lowercase()) else { continue };
        if rest.is_empty() {
            taken.insert(0);
        } else if let Some(number) = rest.strip_prefix('_').and_then(|number| number.parse::<usize>().ok()) {
            taken.insert(number);
        }
    }
    match (0..).find(|number| !taken.contains(number)).unwrap_or_default() {
        0 => folder.join(format!("{name}.{extension}")),
        number => folder.join(format!("{name}_{number}.{extension}")),
    }
}

/// The text of Change Language for files; none unless all of them are scratch files (`ChangeLanguageAction.update`).
pub(crate) fn change_language_text(files: &[MachinePathBuf], cx: &App) -> Option<String> {
    if files.is_empty() || !files.iter().all(|file| is_scratch(file) && !crate::files::is_folder(file, cx)) {
        return None;
    }
    let mut names: Vec<_> = files.iter().map(|file| file_type::of_file(file).language_name()).collect();
    names.sort_unstable();
    names.dedup();
    let name = match names.as_slice() {
        [name] => (*name).to_owned(),
        names => message(LANG_BUNDLE, "scratch.file.actions.0.different.languages.number", &[&names.len().to_string()], cx),
    };
    Some(message(LANG_BUNDLE, "scratch.file.action.change.language.action", &[&name], cx))
}

/// The names that files get in another language (`updateFileExtension`); those that have it already stay.
pub(crate) fn renamed_for(
    files: &[MachinePathBuf],
    language: &'static FileType,
    is_there: impl Fn(&MachinePath) -> bool,
) -> Vec<(MachinePathBuf, MachinePathBuf)> {
    let Some(extension) = language.default_extension() else { return Vec::new() };
    let mut files: Vec<_> = files.iter().filter(|file| file_type::of_file(file) != language).collect();
    files.sort_by_key(|file| file.file_name().unwrap_or_default().to_string_lossy().to_lowercase());
    let mut renamed: Vec<(MachinePathBuf, MachinePathBuf)> = Vec::new();
    for file in files {
        // `VfsUtil.getNextAvailableName`, once the files before have their new names.
        let stem = file.file_stem().unwrap_or_default().to_string_lossy();
        let is_taken = |path: &MachinePathBuf| {
            renamed.iter().any(|(_, new)| new == path) || is_there(path) && !renamed.iter().any(|(old, _)| old == path)
        };
        let numbered = (1..).map(|number| file.with_file_name(format!("{stem}_{number}.{extension}")));
        let mut names = std::iter::once(file.with_file_name(format!("{stem}.{extension}"))).chain(numbered);
        let Some(new) = names.find(|name| !is_taken(name)) else { continue };
        renamed.push((file.clone(), new));
    }
    renamed
}

/// `ShowFilesPopupAction.getPlaces`: the scratch files, by name, with the time of their last change.
pub(crate) fn files(cx: &mut App) -> BoxFuture<'static, Vec<Entry>> {
    let Some(root) = scratch_dir() else { return async { Vec::new() }.boxed() };
    let worker = workers::of_project(&root, cx);
    async move { files_in(root, &worker).await }.boxed()
}

async fn files_in(root: MachinePathBuf, worker: &ProjectWorker) -> Vec<Entry> {
    /// `getPlaces`.
    const MOST: usize = 1000;
    let mut found = Vec::new();
    let mut folders = vec![root];
    while !folders.is_empty() && found.len() < MOST {
        for (_, entries) in project_files::read_with(worker, std::mem::take(&mut folders), true).await {
            let (inner, files): (Vec<_>, Vec<_>) = entries.into_iter().partition(|entry| entry.is_folder);
            folders.extend(inner.into_iter().filter(|folder| !folder.is_link).map(|folder| folder.path));
            found.extend(files);
        }
    }
    found.truncate(MOST);
    let name = |entry: &Entry| entry.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    found.sort_by(|a, b| jolt_ui::strings::natural_compare(&name(a), &name(b)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(folder: &MachinePath) -> Vec<Entry> {
        let name = |entry: std::fs::DirEntry| {
            let mark = if entry.path().is_dir() { "/" } else { "" };
            entry.file_name().into_string().unwrap() + mark
        };
        let names: Vec<_> = std::fs::read_dir(folder.as_local().unwrap()).unwrap().map(|entry| name(entry.unwrap())).collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        crate::project_files::Folders::of_test(folder, &names).get(folder).unwrap().entries.clone()
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[gpui::test]
    fn files_in_folders_by_name(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().to_path_buf();
        std::fs::create_dir_all(root.join("sub/inner")).unwrap();
        for name in ["scratch_10.txt", "sub/scratch_2.txt", "sub/inner/a.py"] {
            std::fs::write(root.join(name), "text").unwrap();
        }
        let worker = cx.update(|cx| {
            workers::start(cx);
            workers::of_project(MachinePath::new(&root), cx)
        });
        let found = crate::test_support::wait(Box::pin(async move { files_in(root.into(), &worker).await }), cx);
        let found: Vec<_> = found
            .iter()
            .map(|file| (file.path.strip_prefix(MachinePath::new(folder.path())).unwrap(), file.details.unwrap().size))
            .collect();
        assert_eq!(found, ["sub/inner/a.py", "sub/scratch_2.txt", "scratch_10.txt"].map(|name| (MachinePath::new(name), 4)));
    }

    #[test]
    fn plain_text_stays_in_the_upper_part() {
        assert_eq!(recent_names(Vec::new()), names(&["PLAIN_TEXT"]));
        assert_eq!(recent_names(names(&["Rust", "Go"])), names(&["Rust", "Go", "PLAIN_TEXT"]));
        assert_eq!(recent_names(names(&["Rust", "Go", "CSS", "HTML"])), names(&["Rust", "Go", "CSS", "PLAIN_TEXT"]));
        assert_eq!(recent_names(names(&["PLAIN_TEXT", "Go", "CSS", "HTML"])), names(&["PLAIN_TEXT", "Go", "CSS", "HTML"]));
    }

    #[test]
    fn the_language_used_last_is_first() {
        assert_eq!(with_used(names(&["Go", "Rust"]), "Rust"), names(&["Rust", "Go"]));
        assert_eq!(with_used(names(&["Go", "Rust", "CSS", "HTML"]), "XML"), names(&["XML", "Go", "Rust", "CSS"]));
    }

    #[test]
    fn languages_by_name() {
        let names: Vec<_> = languages().iter().map(|language| language.language_name()).collect();
        assert_eq!(names[..5], [".gitignore (GitIgnore)", ".ignore (IgnoreLang)", "AnalysisIgnore", "C", "C#"]);
        assert!(names.contains(&"EditorConfig") && names.contains(&"Plain text") && names.contains(&"SVG"));
        assert!(!names.contains(&"Image") && !names.contains(&"Directory") && !names.contains(&"Unknown"));
        // A file with a language's extension is of that language.
        for language in languages() {
            let file = format!("scratch.{}", language.default_extension().unwrap());
            assert_eq!(file_type::of_file(MachinePath::new(&file)).name, language.name);
        }
    }

    #[test]
    fn languages_of_selected_text() {
        let name = |path: &str| language_of_selection(MachinePath::new(path)).name;
        assert_eq!(name("/a/main.rs"), "Rust");
        assert_eq!(name("/a/.gitignore"), "GitIgnore file");
        assert_eq!(name("/a/LICENSE"), "PLAIN_TEXT");
        assert_eq!(name("/a/what.is-this"), "PLAIN_TEXT");
    }

    #[test]
    fn free_names() {
        let folder = std::env::temp_dir().join(format!("jolt-scratch-names-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(
            next_available(MachinePath::new(&folder), "scratch", "txt", &entries(MachinePath::new(&folder))),
            folder.join("scratch.txt")
        );
        for name in ["Scratch.rs", "scratch_1.txt", "scratch_3.txt", "scratchy.txt"] {
            std::fs::write(folder.join(name), "").unwrap();
        }
        std::fs::create_dir(folder.join("scratch_2")).unwrap();
        assert_eq!(
            next_available(MachinePath::new(&folder), "scratch", "txt", &entries(MachinePath::new(&folder))),
            folder.join("scratch_2.txt")
        );
        assert_eq!(
            next_available(MachinePath::new(&folder), "buffer", "txt", &entries(MachinePath::new(&folder))),
            folder.join("buffer.txt")
        );
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn names_in_another_language() {
        let folder = std::env::temp_dir().join(format!("jolt-scratch-languages-{}", std::process::id()));
        let folder = MachinePathBuf::from(folder);
        std::fs::create_dir(&folder.as_local().unwrap()).unwrap();
        for name in ["scratch.txt", "scratch.rs", "b.txt", "a.go"] {
            std::fs::write(folder.join(name).as_local().unwrap(), "x").unwrap();
        }
        let files = ["scratch.txt", "scratch.rs", "b.txt", "a.go"].map(|name| folder.join(name));
        let rust = languages().into_iter().find(|language| language.name == "Rust").unwrap();
        let found: Vec<_> = renamed_for(&files, rust, crate::test_support::is_there).into_iter().map(|(_, new)| new).collect();
        assert_eq!(found, ["a.rs", "b.rs", "scratch_1.rs"].map(|name| folder.join(name)));
        std::fs::remove_dir_all(folder.as_local().unwrap()).unwrap();
    }
}
