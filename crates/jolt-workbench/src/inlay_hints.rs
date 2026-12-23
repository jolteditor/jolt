// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lsp-impl/src/impl/features/inlayHint/LspInlayHintRendering.kt.

//! The hints that language servers show in a file.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, AppContext as _, Task, WeakEntity, Window};
use jolt_editor::{InlayHint, InlayHintProvider};
use jolt_lsp::Client;
use jolt_ui::documentation_pane::Documentation;

use crate::editor_area::EditorArea;
use crate::language_servers::{LanguageServers, shown_documentation};

pub(crate) struct Hints {
    pub servers: WeakEntity<LanguageServers>,
    pub editors: WeakEntity<EditorArea>,
    pub path: PathBuf,
    /// The last ones found, whose places here are their ids, with the servers that know them.
    pub found: Rc<RefCell<Vec<(Client, jolt_lsp::InlayHint)>>>,
}

impl InlayHintProvider for Hints {
    fn hints(&self, cx: &mut App) -> Option<Task<Option<Vec<InlayHint>>>> {
        let servers = self.servers.upgrade()?;
        let asked: Vec<_> = servers
            .read(cx)
            .runs_of(&self.path)
            .filter_map(|(_, client)| {
                let (hints, client) = (client.inlay_hints(&self.path)?, client.clone());
                Some(async move { Some(hints.await?.into_iter().map(|hint| (client.clone(), hint)).collect::<Vec<_>>()) })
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
            let mut found: Vec<_> = answers.into_iter().flatten().flatten().collect();
            found.sort_by_key(|(_, hint)| hint.offset);
            let shown = found.iter().enumerate().map(|(id, (_, hint))| InlayHint {
                offset: hint.offset,
                parts: hint.parts.iter().map(|part| part.clone().into()).collect(),
                padding: hint.padding,
                id,
            });
            let shown = shown.collect();
            *known.borrow_mut() = found;
            Some(shown)
        }))
    }

    fn tooltip(&self, id: usize, part: Option<usize>, cx: &mut App) -> Option<Task<Option<Documentation>>> {
        let asked = self.found.borrow().get(id).map(|(client, hint)| client.inlay_hint_tooltip(hint, part))?;
        Some(cx.background_spawn(async move { asked.await.filter(|found| !found.is_empty()).map(shown_documentation) }))
    }

    fn leads(&self, id: usize, part: usize, _: &App) -> bool {
        self.found.borrow().get(id).is_some_and(|(client, hint)| hint.has_target(part) || client.resolves_inlay_hints())
    }

    fn open(&self, id: usize, part: usize, window: &mut Window, cx: &mut App) {
        let Some(asked) = self.found.borrow().get(id).map(|(client, hint)| client.inlay_hint_target(hint, part)) else { return };
        let editors = self.editors.clone();
        window
            .spawn(cx, async move |cx| {
                let Some(target) = asked.await else { return };
                editors.update_in(cx, |editors, window, cx| editors.navigate_to_target(&target, window, cx)).ok();
            })
            .detach();
    }
}
