// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/searchEverywhere/shared/src/impl/SeFindToolWindowManager.kt
// - platform/refactoring/src/com/intellij/find/findUsages/PsiElement2UsageTargetAdapter.java
// - platform/lang-impl/src/com/intellij/navigation/DirectoryPresentationProvider.java

//! A tab's search for the Find tool window: all of its results, not only those the popup has
//! loaded.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

use gpui::{App, AsyncApp, SharedString};
use jolt_protocol::FindFiles;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::found_files::FileItem;
use super::ide_message_with;
use crate::find_files::{Buffers, FindRequest, UsageScope, take_usages};
use crate::usage_view::model::{Target, Usage};
use crate::workers;

/// What the tab searches for and where (`openInFindToolWindow`'s `params`).
#[derive(Clone)]
pub(crate) struct TabResults {
    pub(super) query: String,
    /// The names of the sources searched (`SeItemsProvider.displayName`).
    pub(super) sources: Vec<SharedString>,
    pub(super) root: MachinePathBuf,
    pub(super) files: Option<FileResults>,
    /// The classes and symbols the popup has found, which are all the servers gave.
    pub(super) symbols: Vec<jolt_lsp::Target>,
    pub(super) text: Option<FindRequest>,
}

/// The search for files: in those listed, without the types the tab's filter leaves out.
#[derive(Clone)]
pub(super) struct FileResults {
    pub search: FindFiles,
    /// The search that makes usages of the files found.
    pub usages: FindRequest,
}

impl TabResults {
    /// `searcheverywhere.found.matches.title`: the tab's title and the text of the group over all
    /// usages (`setCodeUsagesString`).
    pub fn title(&self, cx: &App) -> String {
        ide_message_with("searcheverywhere.found.matches.title", &[&self.query, &self.sources.join(", ")], cx)
    }

    /// Searches one source after the other, giving `take` what it finds until that has enough, which it can say after `first`
    /// usages. Files with text are usages of all of it; what has none, folders and binary files, are targets.
    pub async fn run(
        self,
        open: &[MachinePathBuf],
        buffers: &Buffers,
        first: usize,
        mut take: impl AsyncFnMut(Vec<Usage>, Vec<Target>) -> bool,
        cx: &mut AsyncApp,
    ) {
        if let Some(files) = self.files {
            let found = cx.update(|cx| workers::ask(&self.root, |_| files.search, cx)).await.unwrap_or_default();
            let machine = self.root.machine();
            let found = found.files.into_iter().map(|file| FileItem::of(&machine, file));
            let has_text = |item: &FileItem| !item.folder && !crate::file_type::of_file(&item.path).is_binary();
            let (texts, others): (Vec<_>, Vec<_>) = found.partition(has_text);
            let others: Vec<_> = others.iter().map(|item| target(&item.path, item.folder, &self.root)).collect();
            if !others.is_empty() && !take(Vec::new(), others).await {
                return;
            }
            let paths: Vec<MachinePathBuf> = texts.into_iter().map(|item| item.path).collect();
            let (mut read, mut goes_on) = (HashSet::new(), true);
            let mut take_read = async |usages: Vec<Usage>| {
                read.extend(usages.iter().map(|usage| usage.path.clone()));
                goes_on = take(usages, Vec::new()).await;
                goes_on
            };
            if !paths.is_empty() {
                files.usages.in_files(paths.clone()).run(open, buffers, first, &mut take_read, cx).await;
            }
            // Those that turn out to have no text either.
            let rest: Vec<_> = paths.iter().filter(|path| !read.contains(*path)).map(|path| target(path, false, &self.root)).collect();
            if !goes_on || !rest.is_empty() && !take(Vec::new(), rest).await {
                return;
            }
        }
        let goes_on = Cell::new(true);
        let mut take_usage = async |usages| {
            goes_on.set(take(usages, Vec::new()).await);
            goes_on.get()
        };
        if !self.symbols.is_empty() {
            let found = cx.update(|cx| UsageScope::everywhere().usages_at(self.symbols, &self.root, buffers, cx));
            take_usages(found, &mut take_usage).await;
        }
        if let Some(text) = self.text.filter(|_| goes_on.get()) {
            text.run(open, buffers, first, &mut take_usage, cx).await;
        }
    }
}

/// `PsiElement2UsageTargetAdapter.update`: a folder with its path (`DirectoryPresentationProvider`), a
/// binary file by its name alone, having no presentation.
fn target(path: &MachinePath, folder: bool, root: &MachinePath) -> Target {
    let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
    let icon = match folder {
        true if path == root => jolt_ui::icons::nodes::MODULE,
        true => jolt_ui::icons::nodes::FOLDER,
        false => crate::file_type::file_icon_for(path),
    };
    Target { path: Arc::new(path.to_owned()), offset: 0, location: folder.then(|| path.display().to_string()), name, folder, icon }
}
