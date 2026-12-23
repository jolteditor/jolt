// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/codeLens/LspCodeVisionProvider.kt
// - platform/lsp/src/api/customization/LspCodeLensCustomizer.kt

//! What language servers tell about the code of a file, in rows above its lines.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, AppContext as _, Entity, Task, WeakEntity, Window};
use jolt_editor::{CodeLens, CodeLensProvider, Editor};
use jolt_lsp::{Client, LensAction};

use crate::editor_area::EditorArea;
use crate::language_servers::LanguageServers;

pub(crate) struct Lenses {
    pub servers: WeakEntity<LanguageServers>,
    pub editors: WeakEntity<EditorArea>,
    pub path: PathBuf,
    /// The last ones found, whose places here are their ids, with the servers that know them.
    pub found: Rc<RefCell<Vec<(Client, jolt_lsp::CodeLens)>>>,
}

impl CodeLensProvider for Lenses {
    fn lenses(&self, cx: &mut App) -> Option<Task<Option<Vec<CodeLens>>>> {
        let servers = self.servers.upgrade()?;
        let asked: Vec<_> = servers
            .read(cx)
            .runs_of(&self.path)
            .filter_map(|(_, client)| {
                let (lenses, client) = (client.code_lenses(&self.path)?, client.clone());
                Some(async move { Some(lenses.await?.into_iter().map(|lens| (client.clone(), lens)).collect::<Vec<_>>()) })
            })
            .collect();
        if asked.is_empty() {
            return None;
        }
        let answers = cx.background_spawn(futures::future::join_all(asked));
        let known = self.found.clone();
        Some(cx.spawn(async move |_| {
            let answers = answers.await;
            if answers.iter().all(Option::is_none) {
                return None;
            }
            let found: Vec<_> = answers.into_iter().flatten().flatten().collect();
            let shown = found.iter().enumerate();
            let shown = shown.map(|(id, (_, lens))| CodeLens { range: lens.range.clone(), text: lens.text.clone().into(), id }).collect();
            *known.borrow_mut() = found;
            Some(shown)
        }))
    }

    /// `codeLensClicked`.
    fn run(&self, id: usize, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        let Some((client, lens)) = self.found.borrow().get(id).cloned() else { return };
        match lens.action() {
            LensAction::Show(targets) => {
                crate::navigation::show_places(self.editors.clone(), editor, lens.text, targets, window, cx);
            }
            LensAction::Run(command) => {
                let ran = client.execute_command(command);
                cx.background_spawn(async move {
                    if let Err(error) = ran.await {
                        log::warn!("{client}: a code lens's command failed: {error}");
                    }
                })
                .detach();
            }
        }
    }
}
