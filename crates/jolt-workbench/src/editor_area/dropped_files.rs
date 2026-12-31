// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/FileDropManager.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorTabbedContainer.kt (EditorTabbedContainerTransferHandler)
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorsSplitters.kt (MyTransferHandler)

//! Files dropped on editors, their tabs or the empty area, from the Project view or another program: they open there.

use super::*;
use gpui::{Div, ExternalPaths, Stateful};

use crate::files;

impl EditorArea {
    /// Lets files be dropped on a group's `pane`.
    pub(super) fn opens_dropped_files(&self, side: usize, pane: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let (area, external) = (cx.weak_entity(), cx.weak_entity());
        let pane = jolt_ui::tree::takes_rows(pane, move |paths: &[MachinePathBuf], window, cx| {
            area.update(cx, |area, cx| area.open_dropped(paths, side, window, cx)).ok();
        });
        pane.on_drop(move |files: &ExternalPaths, window, cx| {
            let files: Vec<_> = files.paths().iter().map(MachinePathBuf::from).collect();
            external.update(cx, |area, cx| area.open_dropped(&files, side, window, cx)).ok();
        })
    }

    /// `FileDropManager.openFiles`.
    fn open_dropped(&mut self, paths: &[MachinePathBuf], side: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.remember(cx);
        for path in paths.iter().filter(|path| files::exists(path, cx)).collect::<Vec<_>>() {
            if files::is_folder(path, cx) {
                // No editor takes a folder: `navigateToFile` selects it in the Project view.
                cx.emit(EditorAreaEvent::SelectInProject(path.clone()));
            } else {
                self.open_in_side(side, path.clone(), None, window, cx);
            }
        }
        cx.notify();
    }
}
