// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/editorconfig/backend/src/plugincomponents/EditorConfigPropertiesService.kt
// - plugins/editorconfig/backend/src/configmanagement/extended/EditorConfigCodeStyleSettingsModifier.kt
// - plugins/editorconfig/backend/src/configmanagement/extended/EditorConfigIntellijNameUtil.java
// - plugins/editorconfig/backend/src/configmanagement/EditorConfigTrailingSpacesOptionsProvider.kt
// - plugins/editorconfig/backend/src/configmanagement/ConfigEncodingManager.kt
// - plugins/editorconfig/backend/src/configmanagement/EditorConfigActionUtil.java
// - platform/lang-impl/src/com/intellij/psi/codeStyle/DetectableIndentOptionsProvider.java (when the text's indentation counts)

//! What `.editorconfig` files, and the choices of the status bar's indents widget, ask for each file.

mod file;
mod glob;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use gpui::App;
use jolt_editor::charset::Charset;
use jolt_editor::code_style::{CodeStyle, CodeStylesChanged};
use jolt_editor::document::Endings;
use jolt_protocol::{FileAbove, ReadFilesAbove};
use jolt_settings::ProjectProperties;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use file::ConfigFile;

pub(crate) const FILE_NAME: &str = ".editorconfig";

use crate::workers;

/// `EditorConfigSettings.ENABLED` and `CodeStyleSettings.AUTODETECT_INDENTS`, of a project.
const ENABLED: &str = "editorconfig.enabled";
const DETECTS_INDENTS: &str = "code.style.autodetect.indents";

/// `CodeStyleConstraints`.
const MAX_RIGHT_MARGIN: usize = 1000;
const MAX_INDENT_SIZE: usize = 32;
const MAX_TAB_SIZE: usize = 16;

struct Project {
    root: MachinePathBuf,
    enabled: bool,
    detects_indents: bool,
}

/// A folder's file, as it was read.
struct Folder {
    /// `None` without a file. The inner one is `None` if it can't be read.
    content: Option<Option<Vec<u8>>>,
    config: Config,
}

#[derive(Clone)]
enum Config {
    Missing,
    /// It doesn't count, nor do those in the folders above.
    Broken,
    Read(Arc<ConfigFile>),
}

#[derive(Default)]
struct State {
    projects: Vec<Project>,
    /// The files whose own indentation was rejected (`myDiscardedOptions`).
    rejected: HashSet<MachinePathBuf>,
    folders: HashMap<MachinePathBuf, Folder>,
    /// The folders for which the worker hasn't answered.
    asked: HashSet<MachinePathBuf>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|error| error.into_inner())
}

fn asked_for(folder: &MachinePath) -> ReadFilesAbove {
    ReadFilesAbove { path: workers::folder(&folder.join(FILE_NAME)), name: FILE_NAME.to_owned() }
}

/// Has the files read that are for the one at `path`, unless they are known. Without an answer in time they count once it is there.
fn learn(path: &MachinePath) {
    let Some(folder) = path.parent().filter(|folder| folder.is_absolute()) else { return };
    let is_new = {
        let mut state = state();
        !state.folders.contains_key(folder) && state.asked.insert(folder.to_owned())
    };
    if !is_new {
        return;
    }
    let of = folder.to_owned();
    let answered = move |files, cx: Option<&mut App>| {
        let has_changed = state().take(&of, files);
        if let Some(cx) = cx.filter(|_| has_changed) {
            changed(cx);
        }
    };
    if !workers::ask_from_anywhere(&folder.machine(), asked_for(folder), answered) {
        state().asked.remove(folder);
    }
}

impl State {
    /// The project that a file is in, the innermost one.
    fn project_of(&self, path: &MachinePath) -> Option<&Project> {
        self.projects.iter().filter(|project| path.starts_with(&project.root)).max_by_key(|project| project.root.as_os_str().len())
    }

    fn config_of(&self, folder: &MachinePath) -> Config {
        self.folders.get(folder).map_or(Config::Missing, |folder| folder.config.clone())
    }

    /// Takes what was read in `folder` and in those that it is in. Whether something counts that didn't, or the other way round.
    fn take(&mut self, folder: &MachinePath, files: Vec<FileAbove>) -> bool {
        self.asked.remove(folder);
        let machine = folder.machine();
        let mut files: HashMap<_, _> = files.into_iter().map(|file| (machine.path(&file.folder), file.content)).collect();
        let mut has_changed = false;
        for folder in folder.ancestors() {
            let content = files.remove(folder);
            if self.folders.get(folder).is_some_and(|known| known.content == content) {
                continue;
            }
            let config = match &content {
                None => Config::Missing,
                Some(Some(bytes)) => {
                    ConfigFile::parse(&String::from_utf8_lossy(bytes)).map_or(Config::Broken, |file| Config::Read(Arc::new(file)))
                }
                Some(None) => {
                    log::warn!("Cannot read {}", folder.join(FILE_NAME).display());
                    Config::Broken
                }
            };
            has_changed |= content.is_some();
            let before = self.folders.insert(folder.to_owned(), Folder { content, config });
            has_changed |= before.is_some();
        }
        has_changed
    }

    /// The files that are for the one at `path`, with their folders, the closest first (`relevantEditorConfigsFor`).
    fn files_for(&self, path: &MachinePath) -> Vec<(MachinePathBuf, Arc<ConfigFile>)> {
        let mut files = Vec::new();
        for folder in path.ancestors().skip(1) {
            match self.config_of(folder) {
                Config::Missing => {}
                Config::Broken => break,
                Config::Read(file) => {
                    let is_root = file.is_root;
                    files.push((folder.to_owned(), file));
                    if is_root {
                        break;
                    }
                }
            }
        }
        files
    }

    /// Those that count (`Utils.isEnabled`).
    fn active_files_for(&self, path: &MachinePath) -> Vec<(MachinePathBuf, Arc<ConfigFile>)> {
        if self.project_of(path).is_none_or(|project| project.enabled) { self.files_for(path) } else { Vec::new() }
    }

    /// Never in plain text: `IndentOptionsDetectorImpl.calcLineIndentInfo` needs the language's formatter.
    fn detects_indents(&self, path: &MachinePath) -> bool {
        let project_detects = self.project_of(path).is_none_or(|project| project.detects_indents);
        project_detects && !self.rejected.contains(path) && jolt_syntax::Language::for_path(path).is_some()
    }
}

/// `mergeEditorConfigs`: what is closer to the file, and later in a file, counts.
fn merged(path: &MachinePath, files: &[(MachinePathBuf, Arc<ConfigFile>)]) -> HashMap<String, String> {
    let mut merged = HashMap::new();
    for (folder, file) in files.iter().rev() {
        let Some(path) = path.strip_prefix(folder).ok().and_then(MachinePath::to_str) else { continue };
        let path = if cfg!(windows) { path.replace('\\', "/") } else { path.to_owned() };
        merged.extend(file.properties(&path).cloned());
    }
    merged
}

/// What the properties ask for a file in a language (`processOptions`).
fn apply(properties: &HashMap<String, String>, language: Option<&str>, style: &mut CodeStyle) {
    let value = |name: &str| {
        // `EditorConfigIntellijNameUtil`: a language's own ones count before the standard's, and
        // those before IntelliJ's for all languages.
        let own = language.map(|language| format!("ij_{}_{name}", language.replace('_', "")));
        let names = own.into_iter().chain([name.to_owned(), format!("ij_any_{name}"), format!("ij_{name}")]);
        let found = names.filter_map(|name| properties.get(&name)).next()?.to_lowercase();
        // `isEmpty`: said not to be asked for.
        (!matches!(found.as_str(), "" | "unset" | "none")).then_some(found)
    };
    let number = |name: &str, most: usize| value(name)?.parse().ok().filter(|number| (1..=most).contains(number));
    let flag = |name: &str| value(name)?.parse::<bool>().ok();

    style.tabs = value("indent_style").and_then(|style| match style.as_str() {
        "tab" => Some(true),
        "space" => Some(false),
        _ => None,
    });
    let own_tab_size = number("tab_width", MAX_TAB_SIZE);
    // `preprocessValue`: a level that is a tab is as wide as that.
    let is_tab = value("indent_size").is_some_and(|size| size == "tab");
    // `getExplicitTabSize`.
    let standard = |name: &str| properties.get(name).and_then(|size| size.parse().ok()).filter(|size| (1..=MAX_TAB_SIZE).contains(size));
    let tab_width = standard("tab_width");
    let level = if is_tab { tab_width.or(Some(DEFAULT_TAB_SIZE)) } else { number("indent_size", MAX_INDENT_SIZE) };
    // A level asked for in a language's own words has nothing to do with tabs.
    let plain = if is_tab { level } else { standard("indent_size") };
    style.indent_size = if style.tabs == Some(true) && level == plain { tab_width.or(level) } else { level };
    style.tab_size = own_tab_size.or(plain);
    // `getDependentProperties`.
    style.continuation = number("continuation_indent_size", MAX_INDENT_SIZE).or(style.indent_size);
    style.right_margin = match value("max_line_length").as_deref() {
        Some("off") => Some(MAX_RIGHT_MARGIN),
        _ => number("max_line_length", MAX_RIGHT_MARGIN),
    };
    style.endings = value("end_of_line").and_then(|endings| match endings.as_str() {
        "lf" => Some(Endings::Lf),
        "cr" => Some(Endings::Cr),
        "crlf" => Some(Endings::Crlf),
        _ => None,
    });
    // `ConfigEncodingCharsetUtil`.
    style.charset = value("charset").and_then(|charset| match charset.as_str() {
        "latin1" => Some((Charset::ISO_8859_1, false)),
        "utf-8" => Some((Charset::UTF_8, false)),
        "utf-8-bom" => Some((Charset::UTF_8, true)),
        "utf-16be" => Some((Charset::UTF_16BE, true)),
        "utf-16le" => Some((Charset::UTF_16LE, true)),
        _ => None,
    });
    style.strips_spaces = flag("trim_trailing_whitespace");
    style.ensures_line_break = flag("insert_final_newline");
}

/// `CodeStyleDefaults.DEFAULT_TAB_SIZE`.
const DEFAULT_TAB_SIZE: usize = 4;

fn style_of(path: &MachinePath) -> Arc<CodeStyle> {
    learn(path);
    let state = state();
    let mut style = CodeStyle { detects_indents: state.detects_indents(path), ..CodeStyle::default() };
    let files = state.active_files_for(path);
    drop(state);
    if !files.is_empty() {
        apply(&merged(path, &files), jolt_syntax::Language::for_path(path).map(|language| language.name), &mut style);
    }
    Arc::new(style)
}

/// Has the documents ask here what is asked for their files.
pub(crate) fn install() {
    jolt_editor::code_style::set_source(style_of);
}

/// Before the files of the project in `root` are opened.
pub(crate) fn project_opened(root: &MachinePath) {
    let is_on = |key| ProjectProperties::get(root, key).and_then(|value| value.as_bool()).unwrap_or(true);
    let project = Project { root: root.to_owned(), enabled: is_on(ENABLED), detects_indents: is_on(DETECTS_INDENTS) };
    let projects = &mut state().projects;
    projects.retain(|project| project.root != root);
    projects.push(project);
}

/// `fireCodeStyleSettingsChanged`.
fn changed(cx: &mut App) {
    cx.set_global(CodeStylesChanged);
}

fn change_project(root: &MachinePath, key: &str, value: bool, change: impl Fn(&mut Project), cx: &mut App) {
    ProjectProperties::set(root, key, value.into());
    state().projects.iter_mut().filter(|project| project.root == root).for_each(change);
    changed(cx);
}

/// Whether a project uses the files (`Utils.isEnabled`).
pub(crate) fn is_enabled(root: &MachinePath) -> bool {
    state().projects.iter().find(|project| project.root == root).is_none_or(|project| project.enabled)
}

/// `EditorConfigActionUtil.setEditorConfigEnabled`.
pub(crate) fn set_enabled(root: &MachinePath, enabled: bool, cx: &mut App) {
    change_project(root, ENABLED, enabled, |project| project.enabled = enabled, cx);
}

/// `setIndentDetectionEnabled`.
pub(crate) fn set_detects_indents(root: &MachinePath, detects: bool, cx: &mut App) {
    if !detects {
        state().rejected.clear();
    }
    change_project(root, DETECTS_INDENTS, detects, |project| project.detects_indents = detects, cx);
}

/// Whether the indentation that a file's text has counts for new lines (`disableForFile`).
pub(crate) fn set_rejected(path: &MachinePath, rejected: bool, cx: &mut App) {
    if rejected {
        state().rejected.insert(path.to_owned());
    } else {
        state().rejected.remove(path);
    }
    changed(cx);
}

/// Reads again the files that were changed, made or deleted since they were read.
pub(crate) fn refresh(cx: &mut App) {
    let folders: Vec<MachinePathBuf> = {
        let state = state();
        let above: HashSet<_> = state.folders.keys().filter_map(|folder| folder.parent()).collect();
        // Each is read with those that it is in.
        state.folders.keys().filter(|folder| !above.contains(folder.as_path())).cloned().collect()
    };
    let answers: Vec<_> = folders.iter().map(|folder| workers::ask(folder, |_| asked_for(folder), cx)).collect();
    let take = move |answers: Vec<Option<Vec<FileAbove>>>, cx: &mut App| {
        let mut has_changed = false;
        for (folder, files) in folders.iter().zip(answers) {
            has_changed |= files.is_some_and(|files| state().take(folder, files));
        }
        if has_changed {
            changed(cx);
        }
    };
    match workers::in_time(futures::future::join_all(answers), cx) {
        Ok(answers) => take(answers, cx),
        Err(later) => cx
            .spawn(async move |cx| {
                let answers = later.await;
                cx.update(|cx| take(answers, cx));
            })
            .detach(),
    }
}

/// Where a file's indentation comes from (`CodeStyleStatusBarWidget.getUiContributor`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum IndentSource {
    /// These files, the closest first (`EditorConfigCodeStyleStatusBarUIContributor`).
    EditorConfig(Vec<MachinePathBuf>),
    /// Its text (`DetectableIndentOptionsProvider`), unless that was rejected.
    Text { rejected: bool },
    /// Its language.
    Language,
}

pub(crate) fn indent_source(path: &MachinePath) -> IndentSource {
    learn(path);
    let state = state();
    let files = state.active_files_for(path);
    if !files.is_empty() {
        return IndentSource::EditorConfig(files.into_iter().map(|(folder, _)| folder.join(FILE_NAME)).collect());
    }
    let rejected = state.rejected.contains(path);
    if rejected || state.detects_indents(path) { IndentSource::Text { rejected } } else { IndentSource::Language }
}

/// Whether the file at `path` is in a project that uses the files, or in none (`Utils.isEnabledFor`).
pub(crate) fn is_active_for(path: &MachinePath) -> bool {
    state().project_of(path).is_none_or(|project| project.enabled)
}

/// Whether there are files for one at `path` that don't count because the project doesn't use them.
pub(crate) fn is_disabled_for(path: &MachinePath) -> bool {
    learn(path);
    let state = state();
    state.project_of(path).is_some_and(|project| !project.enabled) && !state.files_for(path).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(text: &str, name: &str) -> CodeStyle {
        let files = [(MachinePathBuf::from("/p"), Arc::new(ConfigFile::parse(text).unwrap()))];
        let path = MachinePath::new("/p/x").join(name);
        let mut style = CodeStyle::default();
        apply(&merged(&path, &files), jolt_syntax::Language::for_path(&path).map(|language| language.name), &mut style);
        style
    }

    fn indents(text: &str) -> (Option<bool>, Option<usize>, Option<usize>, Option<usize>) {
        let style = style(&format!("[*]\n{text}"), "a.rs");
        (style.tabs, style.indent_size, style.tab_size, style.continuation)
    }

    #[test]
    fn levels_and_tabs() {
        assert_eq!(indents("indent_size=2\n"), (None, Some(2), Some(2), Some(2)));
        assert_eq!(indents("indent_style=space\nindent_size=3\ntab_width=8\n"), (Some(false), Some(3), Some(8), Some(3)));
        assert_eq!(indents("indent_style=tab\n"), (Some(true), None, None, None));
        assert_eq!(indents("indent_style=tab\nindent_size=2\n"), (Some(true), Some(2), Some(2), Some(2)));
        assert_eq!(indents("indent_style=tab\nindent_size=2\ntab_width=8\n"), (Some(true), Some(8), Some(8), Some(8)));
        assert_eq!(indents("indent_style=tab\nindent_size=tab\ntab_width=8\n"), (Some(true), Some(8), Some(8), Some(8)));
        assert_eq!(indents("indent_size=tab\n"), (None, Some(4), Some(4), Some(4)));
        assert_eq!(indents("indent_size=2\ncontinuation_indent_size=6\n"), (None, Some(2), Some(2), Some(6)));
        assert_eq!(indents("indent_size=0\ntab_width=1000\nindent_style=x\n"), (None, None, None, None));
        // Unset again, and a language's own.
        assert_eq!(indents("indent_size=2\n[*.rs]\nindent_size=unset\n"), (None, None, None, None));
        assert_eq!(indents("ij_rust_indent_size=8\nindent_size=2\nij_java_indent_size=5\n"), (None, Some(8), Some(2), Some(8)));
        assert_eq!(indents("indent_style=tab\nij_rust_indent_size=7\n"), (Some(true), Some(7), None, Some(7)));
    }

    #[test]
    fn the_rest() {
        let found = style(
            "[*]\nmax_line_length = off\nend_of_line = CRLF\ncharset = utf-16le\ntrim_trailing_whitespace = TRUE\ninsert_final_newline = false\n[*.md]\nmax_line_length=80\ntrim_trailing_whitespace = false\n",
            "a.md",
        );
        assert_eq!((found.right_margin, found.endings), (Some(80), Some(Endings::Crlf)));
        assert_eq!(
            (found.charset, found.strips_spaces, found.ensures_line_break),
            (Some((Charset::UTF_16LE, true)), Some(false), Some(false))
        );
        assert_eq!(style("[*]\nmax_line_length = off\n", "a").right_margin, Some(MAX_RIGHT_MARGIN));
        assert_eq!(style("[*.c]\nmax_line_length = 80\n", "a"), CodeStyle::default());
    }

    /// As the worker reads them.
    fn files_above(folder: &MachinePath) -> Vec<FileAbove> {
        let file = |folder: &MachinePath| {
            Some(FileAbove {
                folder: workers::folder(folder),
                content: Some(std::fs::read(folder.join(FILE_NAME).as_local().unwrap()).ok()?),
            })
        };
        folder.ancestors().filter_map(file).collect()
    }

    #[test]
    fn folders() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let write = |name: &str, text: &str| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(".editorconfig", "root=true\n[*]\nindent_size=2\nmax_line_length=90\n[/b/*.c]\nmax_line_length=70\n");
        write("a/.editorconfig", "[*.c]\nindent_size=8\n");
        write("a/broken/.editorconfig", "[*\n");
        write("a/top/.editorconfig", "root = true\n");
        let mut state = State::default();
        let mut found = |name: &str| {
            let path = root.join(name);
            let folder = path.parent().unwrap();
            state.take(MachinePath::new(folder), files_above(MachinePath::new(folder)));
            let files = state.active_files_for(MachinePath::new(&path));
            let mut style = CodeStyle::default();
            apply(&merged(MachinePath::new(&path), &files), None, &mut style);
            (files.len(), style.indent_size, style.right_margin)
        };
        assert_eq!(found("x.c"), (1, Some(2), Some(90)));
        assert_eq!(found("b/x.c"), (1, Some(2), Some(70)));
        assert_eq!(found("a/x.c"), (2, Some(8), Some(90)));
        assert_eq!(found("a/x.d"), (2, Some(2), Some(90)));
        assert_eq!(found("a/broken/x.c"), (0, None, None));
        assert_eq!(found("a/top/x.c"), (1, None, None));
        // They are for themselves too.
        assert_eq!(found("a/.editorconfig"), (2, Some(2), Some(90)));
        // A project that doesn't use them.
        state.projects.push(Project { root: root.join("a").into(), enabled: false, detects_indents: true });
        assert_eq!(state.active_files_for(MachinePath::new(&root.join("a/x.c"))).len(), 0);
        assert_eq!(state.files_for(MachinePath::new(&root.join("a/x.c"))).len(), 2);
        assert_eq!(state.active_files_for(MachinePath::new(&root.join("x.c"))).len(), 1);
        // Indents are found in code only.
        assert!(
            state.detects_indents(MachinePath::new(&root.join("x.c"))) && !state.detects_indents(MachinePath::new(&root.join("x.txt")))
        );
    }
}
