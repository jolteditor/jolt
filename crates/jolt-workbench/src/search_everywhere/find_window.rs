// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/searchEverywhere/shared/src/impl/SeFindToolWindowManager.kt
// - platform/refactoring/src/com/intellij/find/findUsages/PsiElement2UsageTargetAdapter.java
// - platform/lang-impl/src/com/intellij/navigation/DirectoryPresentationProvider.java

//! A tab's search for the Find tool window: all of its results, not only those the popup has
//! loaded.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui::{App, SharedString};

use super::{Listing, files, ide_message_with};
use crate::find_files::{Buffers, FindRequest, UsageScope, usages_at};
use crate::usage_view::model::{Target, Usage};

/// What the tab searches for and where (`openInFindToolWindow`'s `params`).
#[derive(Clone)]
pub(crate) struct TabResults {
    pub(super) query: String,
    /// The names of the sources searched (`SeItemsProvider.displayName`).
    pub(super) sources: Vec<SharedString>,
    pub(super) root: PathBuf,
    pub(super) files: Option<FileResults>,
    /// The classes and symbols the popup has found, which are all the servers gave.
    pub(super) symbols: Vec<jolt_lsp::Target>,
    pub(super) text: Option<FindRequest>,
}

/// The search for files: in those listed, without the types the tab's filter leaves out.
#[derive(Clone)]
pub(super) struct FileResults {
    pub listing: Listing,
    pub hidden: BTreeSet<String>,
    /// The search that makes usages of the files found.
    pub usages: FindRequest,
}

impl TabResults {
    /// `searcheverywhere.found.matches.title`: the tab's title and the text of the group over all
    /// usages (`setCodeUsagesString`).
    pub fn title(&self, cx: &App) -> String {
        ide_message_with("searcheverywhere.found.matches.title", &[&self.query, &self.sources.join(", ")], cx)
    }

    /// Searches one source after the other. Files with text are usages of all of it; what has none,
    /// folders and binary files, are targets.
    pub async fn run(self, open: &[PathBuf], buffers: &Buffers, cancel: &AtomicBool, mut report: impl FnMut(Vec<Usage>, Vec<Target>)) {
        if let Some(files) = self.files {
            let listed = files.listing.await;
            let mut found = files::search(&self.query, &self.root, &listed, cancel);
            files::leave_out(&mut found, &files.hidden);
            let has_text = |item: &files::FileItem| !item.folder && !crate::file_type::of_file(&item.path).is_binary();
            let (texts, others): (Vec<_>, Vec<_>) = found.into_iter().partition(has_text);
            report(Vec::new(), others.iter().map(|item| target(&item.path, item.folder, &self.root)).collect());
            let paths: Vec<PathBuf> = texts.into_iter().map(|item| item.path).collect();
            let mut read = HashSet::new();
            files.usages.in_files(paths.clone()).run(open, buffers, cancel, |usages| {
                read.extend(usages.iter().map(|usage| usage.path.clone()));
                report(usages, Vec::new());
            });
            // Those that turn out to have no text either.
            if !cancel.load(std::sync::atomic::Ordering::Relaxed) {
                let rest = paths.iter().filter(|path| !read.contains(*path));
                report(Vec::new(), rest.map(|path| target(path, false, &self.root)).collect());
            }
        }
        if !self.symbols.is_empty() {
            let scope = UsageScope::everywhere();
            usages_at(self.symbols, &self.root, &scope, buffers, cancel, |usages| report(usages, Vec::new()));
        }
        if let Some(text) = self.text {
            text.run(open, buffers, cancel, |usages| report(usages, Vec::new()));
        }
    }
}

/// `PsiElement2UsageTargetAdapter.update`: a folder with its path (`DirectoryPresentationProvider`), a
/// binary file by its name alone, having no presentation.
fn target(path: &Path, folder: bool, root: &Path) -> Target {
    let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
    let icon = match folder {
        true if path == root => jolt_ui::icons::nodes::MODULE,
        true => jolt_ui::icons::nodes::FOLDER,
        false => crate::file_type::file_icon_for(path),
    };
    Target { path: Arc::new(path.to_owned()), offset: 0, location: folder.then(|| path.display().to_string()), name, folder, icon }
}
