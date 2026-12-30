// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/highlighting/LspDocumentLinkCache.kt
// - platform/lsp-impl/src/impl/features/navigation/LspImplicitReferenceProvider.kt

//! What language servers know to lead somewhere in a file's text, and the colors that they find in it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, Task, WeakEntity, Window};
use jolt_editor::{ColorProvider, LinkProvider, TextLink};
use jolt_lsp::{Client, DocumentLink, LinkTarget};

use crate::editor_area::{EditorArea, EditorAreaEvent};
use crate::language_servers::{LanguageServers, answers_of};

pub(crate) struct Links {
    pub servers: WeakEntity<LanguageServers>,
    pub editors: WeakEntity<EditorArea>,
    pub path: PathBuf,
    /// The last ones found, whose places here are their ids, with the servers that know them.
    pub found: Rc<RefCell<Vec<(Client, DocumentLink)>>>,
}

impl LinkProvider for Links {
    fn links(&self, cx: &mut App) -> Option<Task<Option<Vec<TextLink>>>> {
        let answers = answers_of(&self.servers, &self.path, Client::document_links, cx)?;
        let known = self.found.clone();
        Some(cx.spawn(async move |_| {
            let mut found = answers.await?;
            found.sort_by_key(|(_, link)| link.range.start);
            let shown = found.iter().enumerate().map(|(id, (_, link))| TextLink {
                range: link.range.clone(),
                tooltip: link.tooltip().map(|text| text.to_owned().into()),
                is_web: link.is_web(),
                id,
            });
            let shown = shown.collect();
            *known.borrow_mut() = found;
            Some(shown)
        }))
    }

    fn open(&self, id: usize, window: &mut Window, cx: &mut App) -> Task<bool> {
        let asked = self.found.borrow().get(id).map(|(client, link)| client.link_target(link));
        let (Some(asked), editors) = (asked, self.editors.clone()) else { return Task::ready(false) };
        window.spawn(cx, async move |cx| {
            let Some(target) = asked.await else { return false };
            let followed = editors.update_in(cx, |editors, window, cx| match target {
                LinkTarget::Web(address) => cx.open_url(&address),
                LinkTarget::File(path, _) if crate::files::is_folder(&path, cx) => cx.emit(EditorAreaEvent::SelectInProject(path)),
                LinkTarget::File(path, place) => {
                    let range = jolt_lsp::types::Range::new(place, place);
                    editors.navigate_to_target(&jolt_lsp::Target { path, range }, window, cx);
                }
            });
            followed.is_ok()
        })
    }
}

/// `LspDocumentColorCache`.
pub(crate) fn colors(servers: WeakEntity<LanguageServers>, path: PathBuf) -> ColorProvider {
    Rc::new(move |cx| {
        let answers = answers_of(&servers, &path, Client::document_colors, cx)?;
        Some(cx.spawn(async move |_| Some(answers.await?.into_iter().map(|(_, color)| (color.offset, color.rgba)).collect())))
    })
}
