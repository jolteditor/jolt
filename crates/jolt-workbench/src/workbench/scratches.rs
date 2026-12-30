// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/scratch/src/com/intellij/ide/scratch/ScratchFileActions.java
// - platform/lang-impl/src/com/intellij/ide/scratch/ChangeLanguageAction.java

//! The actions on scratch files.

use super::*;
use crate::file_type::FileType;
use crate::main_menu::message;
use crate::scratches::{self, Chosen};

impl Workbench {
    /// `NewFileAction.actionPerformed`: asks for the language of a new scratch file. `path` is the current file or folder; with
    /// `in_editor`, the text selected in its editor may go into the new file.
    pub(crate) fn new_scratch_file(&mut self, path: Option<PathBuf>, in_editor: bool, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editors.read(cx).active_editor().filter(|_| in_editor);
        let selected = editor.and_then(|(path, editor)| {
            let text = editor.read(cx).selected_text().filter(|text| !text.is_empty())?;
            Some((scratches::language_of_selection(&path), text))
        });
        self.new_scratch_file_with(path, selected, in_editor, window, cx);
    }

    /// The new file may take the `selected` text of a language.
    pub(super) fn new_scratch_file_with(
        &mut self,
        path: Option<PathBuf>,
        selected: Option<(&'static FileType, String)>,
        in_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = path.map(|path| if path.is_dir() { path } else { path.parent().map(Path::to_path_buf).unwrap_or_default() });
        let title = scratches::new_file_text(cx);
        let selection = selected.as_ref().map(|(language, _)| *language);
        let popup = scratches::languages_popup(title.clone(), selection, &self.root, window, cx);
        let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            let chosen = match scratches::chosen(&id, &title, &this.root) {
                Some(Chosen::Language(language)) => Some((language, String::new())),
                Some(Chosen::FromSelection) => selected.clone(),
                None => None,
            };
            let Some((language, text)) = chosen else { return };
            let created = crate::editor_area::back_in(window, cx, move |this: &mut Self, path: PathBuf, _, cx| {
                // `IdeView.selectElement`.
                if !in_editor {
                    this.project_view.update(cx, |view, cx| view.select(&path, cx));
                }
            });
            this.editors.update(cx, |editors, cx| editors.create_scratch(language, text, folder.as_deref(), window, cx, created));
        };
        self.show_languages(popup, choose, window, cx);
    }

    /// `showCenteredInCurrentWindow`.
    fn show_languages(
        &mut self,
        popup: Entity<jolt_ui::list_popup::ListPopup>,
        choose: impl Fn(&mut Self, SharedString, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = popup.read(cx).size_for_window(window, cx);
        let position = jolt_ui::popup_window::centered(window.bounds(), size, cx);
        jolt_ui::popup_menu::ContextMenu::show_popup(self, |this| &mut this.context_menu, popup, position, None, choose, window, cx);
    }

    /// `ChangeLanguageAction.actionPerformed`: asks for another language of scratch files.
    pub(super) fn change_language(&mut self, files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if scratches::change_language_text(&files, cx).is_none() {
            return;
        }
        let title: SharedString = message("messages.LangBundle", "scratch.file.action.change.language.title", &[], cx).into();
        let popup = scratches::languages_popup(title.clone(), None, &self.root, window, cx);
        let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            let Some(Chosen::Language(language)) = scratches::chosen(&id, &title, &this.root) else { return };
            let renamed = crate::editor_area::back_in(window, cx, |this: &mut Self, renamed: Vec<_>, _, cx| {
                this.project_view.update(cx, |view, cx| view.relocated(&renamed, cx));
            });
            this.editors.update(cx, |editors, cx| editors.change_language(&files, language, window, cx, renamed));
        };
        self.show_languages(popup, choose, window, cx);
    }
}
