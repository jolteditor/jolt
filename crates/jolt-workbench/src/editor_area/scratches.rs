// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/scratch/ScratchFileCreator.java
// - platform/lang-impl/src/com/intellij/ide/scratch/ScratchLanguageUtil.java
// - platform/scratch/src/com/intellij/ide/scratch/ScratchFileActions.java

//! Making scratch files, and changing their languages.

use super::*;
use crate::file_type::FileType;
use crate::main_menu::message;
use crate::scratches;

/// `ide.scratch.buffers`.
const BUFFERS: usize = 5;
const UI_BUNDLE: &str = "messages.UIBundle";

/// `ScratchFileActions.nextBufferIndex`: the number of the next buffer, over all projects.
fn next_buffer() -> usize {
    static CURRENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    CURRENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % BUFFERS + 1
}

impl EditorArea {
    /// `ScratchFileCreator.doCreateNewScratch`: opens a new scratch file with `text`, next to `folder`'s files if those are
    /// scratch files. Returns where it is.
    pub(crate) fn create_scratch(
        &mut self,
        language: &FileType,
        text: String,
        folder: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PathBuf> {
        let folder = scratches::folder_for(folder)?;
        let path = scratches::next_available(&folder, "scratch", language.default_extension()?);
        self.create_opened(path, text, window, cx)
    }

    fn create_opened(&mut self, path: PathBuf, text: String, window: &mut Window, cx: &mut Context<Self>) -> Option<PathBuf> {
        let command = message(UI_BUNDLE, "file.chooser.create.new.scratch.file.command.name", &[], cx);
        if let Err(error) = self.create_file(&command, &path, text, window, cx) {
            log::error!("cannot create a scratch file: {error}");
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let error = message(UI_BUNDLE, "create.new.file.could.not.create.file.error.message", &[&name], cx);
            let title = message(UI_BUNDLE, "error.dialog.title", &[], cx);
            crate::dialogs::show_error(&title, error, &["OK"], window, |_, _| {}, cx);
            return None;
        }
        self.open(path.clone(), window, cx);
        Some(path)
    }

    /// `ScratchFileActions.NewBufferAction`: opens the next of a few scratch files, emptied.
    pub(crate) fn new_scratch_buffer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = scratches::folder_for(None) else { return };
        let path = folder.join(format!("buffer{}.txt", next_buffer()));
        if !path.is_file() {
            self.create_opened(path, String::new(), window, cx);
            return;
        }
        self.with_document(&path.clone(), window, cx, move |this, editor, window, cx| {
            if let Some(editor) = editor {
                let length = editor.read(cx).document().len_chars();
                let command = message(UI_BUNDLE, "file.chooser.create.new.scratch.file.command.name", &[], cx);
                if length > 0 {
                    this.run_command(&command, true, Vec::new(), vec![(path.clone(), editor, vec![(0..length, String::new())])], None, cx);
                    this.save_again(&path, window, cx);
                }
            }
            this.open(path, window, cx);
        });
    }

    /// `ScratchLanguageUtil.changeLanguage`: gives files the extension of another language.
    pub(crate) fn change_language(
        &mut self,
        files: &[PathBuf],
        language: &'static FileType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(PathBuf, PathBuf)> {
        let renamed = scratches::renamed_for(files, language);
        let command = message("messages.LangBundle", "command.name.change.language", &[], cx);
        // `changeLanguageWithUndo` passes over files that can't be renamed.
        if let Err(error) = self.rename_files(&command, renamed.clone(), window, cx) {
            log::error!("cannot change a language: {error}");
        }
        renamed
    }
}
