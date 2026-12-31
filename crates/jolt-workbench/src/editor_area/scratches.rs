// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/scratch/ScratchFileCreator.java
// - platform/lang-impl/src/com/intellij/ide/scratch/ScratchLanguageUtil.java
// - platform/scratch/src/com/intellij/ide/scratch/ScratchFileActions.java

//! Making scratch files, and changing their languages.

use std::collections::HashSet;

use super::*;
use crate::file_type::FileType;
use crate::main_menu::message;
use crate::project_files::Reader;
use crate::scratches;
use crate::workers;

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
    /// scratch files. `then` gets where it is.
    pub(crate) fn create_scratch(
        &mut self,
        language: &'static FileType,
        text: String,
        folder: Option<&MachinePath>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, MachinePathBuf, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some((folder, extension)) = scratches::folder_for(folder).zip(language.default_extension()) else { return };
        let (reader, read) = (Reader::new(&self.root, cx), folder.clone());
        let files = async move { reader.read(&read).await };
        workers::detach(workers::then_in(files, self, window, cx, move |this, files, window, cx| {
            let path = scratches::next_available(&folder, "scratch", extension, &files);
            this.create_opened(path, text, window, cx, then);
        }));
    }

    fn create_opened(
        &mut self,
        path: MachinePathBuf,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, MachinePathBuf, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let command = message(UI_BUNDLE, "file.chooser.create.new.scratch.file.command.name", &[], cx);
        self.create_file(&command, &path.clone(), text, window, cx, move |this, created, window, cx| {
            if let Err(error) = created {
                log::error!("cannot create a scratch file: {error}");
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let error = message(UI_BUNDLE, "create.new.file.could.not.create.file.error.message", &[&name], cx);
                let title = message(UI_BUNDLE, "error.dialog.title", &[], cx);
                return crate::dialogs::show_error(&title, error, &["OK"], window, |_, _| {}, cx);
            }
            this.open(path.clone(), window, cx);
            then(this, path, window, cx);
        });
    }

    /// `ScratchFileActions.NewBufferAction`: opens the next of a few scratch files, emptied.
    pub(crate) fn new_scratch_buffer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = scratches::folder_for(None) else { return };
        let path = folder.join(format!("buffer{}.txt", next_buffer()));
        if !crate::files::is_file(&path, cx) {
            self.create_opened(path, String::new(), window, cx, |_, _, _, _| {});
            return;
        }
        self.with_document(&path.clone(), window, cx, move |this, editor, window, cx| {
            // It may only now be known not to be there.
            let Some(editor) = editor else { return this.create_opened(path, String::new(), window, cx, |_, _, _, _| {}) };
            let length = editor.read(cx).document().len_chars();
            let command = message(UI_BUNDLE, "file.chooser.create.new.scratch.file.command.name", &[], cx);
            if length > 0 {
                let edits = vec![(path.clone(), editor, vec![(0..length, String::new())])];
                this.run_command(&command, true, Done::default(), edits, None, cx);
                this.save_again(&path, window, cx);
            }
            this.open(path, window, cx);
        });
    }

    /// `ScratchLanguageUtil.changeLanguage`: gives files the extension of another language.
    pub(crate) fn change_language(
        &mut self,
        files: &[MachinePathBuf],
        language: &'static FileType,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<(MachinePathBuf, MachinePathBuf)>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let folders: HashSet<_> = files.iter().filter_map(|file| file.parent()).map(MachinePath::to_owned).collect();
        let (reader, files) = (Reader::new(&self.root, cx), files.to_vec());
        let there = async move {
            let read = futures::future::join_all(folders.iter().map(|folder| reader.read(folder))).await;
            read.into_iter().flatten().map(|entry| entry.path).collect::<HashSet<_>>()
        };
        workers::detach(workers::then_in(there, self, window, cx, move |this, there, window, cx| {
            let renamed = scratches::renamed_for(&files, language, |path| there.contains(path));
            this.rename_for_language(renamed, window, cx, then);
        }));
    }

    fn rename_for_language(
        &mut self,
        renamed: Vec<(MachinePathBuf, MachinePathBuf)>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<(MachinePathBuf, MachinePathBuf)>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let command = message("messages.LangBundle", "command.name.change.language", &[], cx);
        // `changeLanguageWithUndo` passes over files that can't be renamed.
        self.rename_files(&command, renamed.clone(), window, cx, |this, done, window, cx| {
            if let Err(error) = done {
                log::error!("cannot change a language: {error}");
            }
            then(this, renamed, window, cx);
        });
    }
}
