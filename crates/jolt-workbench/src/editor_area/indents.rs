// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/psi/codeStyle/statusbar/CodeStyleStatusBarWidget.kt
// - platform/lang-impl/src/com/intellij/psi/codeStyle/statusbar/CodeStyleStatusBarWidgetFactory.java
// - platform/lang-impl/src/com/intellij/psi/codeStyle/IndentStatusBarUIContributor.java
// - platform/lang-impl/src/com/intellij/psi/codeStyle/DetectableIndentOptionsProvider.java (its actions)
// - plugins/editorconfig/backend/src/configmanagement/extended/EditorConfigCodeStyleStatusBarUIContributor.java
// - plugins/editorconfig/backend/src/configmanagement/EditorConfigActionUtil.java
// - plugins/editorconfig/backend/src/configmanagement/EditorConfigNavigationActionsFactory.kt

//! The status bar's indents widget: how the file is indented, where that comes from, and a popup to change it.

use gpui::{App, AppContext as _, Context, SharedString, Window};
use jolt_editor::Document;
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListPopupEvent, PopupChain};
use jolt_ui::popup_menu::ActionTexts;
use jolt_util::machine_path::MachinePathBuf;

use super::{EditorArea, EditorAreaEvent, TabContent};
use crate::editor_config::{self, IndentSource};

/// EditorConfigBundle's texts.
const EDITOR_CONFIG: &str = "EditorConfig";
const OPEN_FILE: &str = "Open .editorconfig";
const DISABLE_CONFIG: &str = "Disable EditorConfig";
const ENABLE_CONFIG: &str = "Enable EditorConfig";
const SHOW_FILES: &str = "Show Files Related to Project\u{2026}";
/// The Code Style page.
const CODE_STYLE: &str = "preferences.sourceCode";

/// What the widget shows (`MyWidgetState`).
#[derive(Clone, Debug, Default)]
pub(crate) struct IndentState {
    pub text: SharedString,
    pub icon: Option<&'static str>,
    /// Where it comes from (`getHint`).
    pub remark: Option<SharedString>,
    /// Whether the file can get another one.
    pub is_enabled: bool,
}

impl IndentState {
    pub(super) fn of(path: &jolt_util::machine_path::MachinePath, document: &Document, is_enabled: bool, cx: &App) -> Self {
        let style = document.indent_style();
        let (icon, remark) = match editor_config::indent_source(path) {
            IndentSource::EditorConfig(_) => (Some("expui/ide/configFile.svg"), Some(EDITOR_CONFIG.into())),
            IndentSource::Text { rejected } => {
                let detected = !rejected && style != document.without_found_indents().indent_style();
                let remark = detected.then(|| application_message("code.style.indent.option.detected", &[], cx));
                (Some("expui/indentDetection.svg"), remark)
            }
            IndentSource::Language => (None, None),
        };
        Self { text: indent_info(style, cx), icon, remark, is_enabled }
    }
}

/// `getIndentInfo`.
fn indent_info((columns, tabs): (usize, bool), cx: &App) -> SharedString {
    let (key, args) = if tabs { ("indent.status.bar.tab", vec![]) } else { ("indent.status.bar.spaces", vec![columns.to_string()]) };
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    ActionTexts::message("messages.CodeStyleBundle", key, &args, cx).unwrap_or_default()
}

fn application_message(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.ApplicationBundle", key, args, cx).unwrap_or_default()
}

/// `StringUtil.capitalizeWords`.
fn capitalized(text: &str) -> String {
    let word = |word: &str| {
        let mut chars = word.chars();
        chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
    };
    text.split(' ').map(word).collect::<Vec<_>>().join(" ")
}

#[derive(Clone)]
enum Step {
    Open(MachinePathBuf),
    /// The files to open, in a next step.
    Files(Vec<MachinePathBuf>),
    UseConfig(bool),
    ShowFiles,
    /// New lines are indented as the settings say, or as the text is.
    Reject(bool),
    Reindent,
    Configure,
    Detect(bool),
}

#[derive(Default)]
struct Entries {
    entries: Vec<ListEntry>,
    steps: Vec<Step>,
}

impl Entries {
    fn add(&mut self, text: impl Into<SharedString>, step: Step) -> &mut ListItem {
        let item = ListItem::new(self.steps.len().to_string(), text).submenu(matches!(step, Step::Files(_)));
        self.steps.push(step);
        self.entries.push(ListEntry::Item(item));
        match self.entries.last_mut() {
            Some(ListEntry::Item(item)) => item,
            _ => unreachable!(),
        }
    }

    fn step(&self, id: &str) -> Option<Step> {
        self.steps.get(id.parse::<usize>().ok()?).cloned()
    }
}

/// The popup's title and entries (`createPopup`).
fn entries(path: &jolt_util::machine_path::MachinePath, document: &Document, cx: &App) -> (SharedString, Entries) {
    let mut found = Entries::default();
    let language = document.syntax().map_or("Plain text", |syntax| syntax.language().display_name());
    let configure = |found: &mut Entries| {
        // An empty page.
        found.add(application_message("code.style.widget.configure.indents", &[language], cx), Step::Configure).unported = true;
    };
    let title = match editor_config::indent_source(path) {
        IndentSource::EditorConfig(files) => {
            match files.as_slice() {
                [file] => found.add(OPEN_FILE, Step::Open(file.clone())),
                _ => found.add(OPEN_FILE, Step::Files(files)),
            };
            found.add(DISABLE_CONFIG, Step::UseConfig(false));
            found.add(SHOW_FILES, Step::ShowFiles);
            EDITOR_CONFIG.into()
        }
        IndentSource::Text { rejected } => {
            let own = document.without_found_indents().indent_style();
            if rejected {
                // `<html>Indent New Lines with {0}  <span style="color:#{1}">detected</span>`.
                let detected = indent_info(document.found_indents(), cx);
                let text = application_message("code.style.indent.detector.apply", &[&detected, "808080"], cx);
                let text = text.trim_start_matches("<html>");
                let (text, note) = text.split_once("<span").unwrap_or((text, ""));
                let note = note.split_once('>').map_or("", |(_, note)| note.trim_end_matches("</span>"));
                let item = found.add(text.trim_end().to_owned(), Step::Reject(false));
                *item = item.clone().note(note.to_owned());
                found.entries.push(ListEntry::Separator);
            } else if own != document.indent_style() {
                let own = capitalized(&indent_info(own, cx));
                found.add(application_message("code.style.indent.detector.reject", &[&own], cx), Step::Reject(true));
                found.add(application_message("code.style.indent.detector.reindent", &[&own], cx), Step::Reindent);
                found.entries.push(ListEntry::Separator);
            }
            configure(&mut found);
            found.add(application_message("code.style.indent.detector.disable", &[], cx), Step::Detect(false));
            application_message("code.style.indent.detector.title", &[], cx)
        }
        IndentSource::Language => {
            configure(&mut found);
            application_message("code.style.language.settings.indent.provider", &[language], cx)
        }
    };
    if editor_config::is_disabled_for(path) {
        found.add(ENABLE_CONFIG, Step::UseConfig(true));
    }
    // `getActivatingIndentDetectionAction`.
    if editor_config::indent_source(path) == IndentSource::Language && document.syntax().is_some() {
        found.add(application_message("code.style.indent.detector.enable", &[], cx), Step::Detect(true));
    }
    (title, found)
}

/// `EditorConfigPresentationUtil.getFileName`.
fn file_name(path: &jolt_util::machine_path::MachinePath) -> String {
    let folder = path.parent().and_then(jolt_util::machine_path::MachinePath::file_name).unwrap_or_default();
    format!("{}/{}", folder.to_string_lossy(), editor_config::FILE_NAME)
}

impl EditorArea {
    /// The widget's popup, over it.
    pub(crate) fn show_indents_popup(&mut self, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.window_index(window).and_then(|index| self.tabs.get(index)).filter(|tab| !tab.is_read_only()) else { return };
        let TabContent::Editor(editor) = &tab.content else { return };
        let path = tab.path.clone();
        let (title, found) = entries(&path, editor.read(cx).document(), cx);
        let popup = cx.new(|cx| ListPopup::new(Some(title), found.entries.clone(), cx).with_speed_search());
        let size = popup.read(cx).size_for_window(window, cx);
        let origin = jolt_ui::popup_window::over(window.bounds().origin + at, size, cx);
        let origin = jolt_ui::popup_window::fitted(origin, size, window, cx);
        let (area, main_window) = (cx.weak_entity(), window.window_handle());
        PopupChain::open(
            popup,
            origin,
            window,
            move |chain, level, event, cx| {
                let ListPopupEvent::Chosen(id) = event else { return };
                let step = match found.step(id) {
                    Some(Step::Files(files)) if level == 0 => {
                        let files = files.iter().enumerate().map(|(index, file)| ListItem::new(index.to_string(), file_name(file)));
                        let files = files.map(ListEntry::Item).collect();
                        let popup = cx.new(|cx| ListPopup::new(None, files, cx));
                        return chain.open_step(level, popup, cx);
                    }
                    _ if level > 0 => found.steps.iter().find_map(|step| match step {
                        Step::Files(files) => Some(Step::Open(files.get(id.parse::<usize>().ok()?)?.clone())),
                        _ => None,
                    }),
                    step => step,
                };
                chain.close(cx);
                let Some(step) = step else { return };
                // Once the popup's windows are gone.
                let (area, path) = (area.clone(), path.clone());
                cx.defer(move |cx| {
                    main_window
                        .update(cx, |_, window, cx| area.update(cx, |area, cx| area.perform_indent_step(step, path, window, cx)).ok())
                        .ok();
                });
            },
            |_| {},
            cx,
        );
    }

    fn perform_indent_step(&mut self, step: Step, path: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match step {
            Step::Open(file) => self.open(file, window, cx),
            Step::Files(_) => {}
            Step::UseConfig(on) => editor_config::set_enabled(&self.root, on, cx),
            Step::ShowFiles => cx.emit(EditorAreaEvent::FindFile(editor_config::FILE_NAME.to_owned())),
            Step::Reject(on) => editor_config::set_rejected(&path, on, cx),
            Step::Reindent => {
                if let Some(TabContent::Editor(editor)) = self.entry(&path).map(|tab| &tab.content) {
                    editor.clone().update(cx, |editor, cx| editor.reindent_file(cx));
                }
            }
            Step::Configure => self.open_settings(CODE_STYLE, cx),
            Step::Detect(on) => editor_config::set_detects_indents(&self.root, on, cx),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(capitalized("2 spaces"), "2 Spaces");
        assert_eq!(capitalized("Tab"), "Tab");
        assert_eq!(file_name(jolt_util::machine_path::MachinePath::new("/a/b/.editorconfig")), "b/.editorconfig");
    }
}
