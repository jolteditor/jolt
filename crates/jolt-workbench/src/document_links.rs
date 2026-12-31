// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/highlighting/LspDocumentLinkCache.kt
// - platform/lsp-impl/src/impl/features/navigation/LspImplicitReferenceProvider.kt

//! What language servers know to lead somewhere in a file's text, and the colors that they find in it.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, Task, WeakEntity, Window};
use jolt_editor::{ColorProvider, LinkProvider, TextLink};
use jolt_lsp::{Client, DocumentLink, LinkTarget};
use jolt_protocol::{PathType, ReadPathKinds};
use jolt_util::machine_path::MachinePathBuf;

use crate::editor_area::{EditorArea, EditorAreaEvent};
use crate::language_servers::{LanguageServers, answers_of};
use crate::workers;

pub(crate) struct Links {
    pub servers: WeakEntity<LanguageServers>,
    pub editors: WeakEntity<EditorArea>,
    pub path: MachinePathBuf,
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
            let targets = match asked.await {
                Some(LinkTarget::Web(address)) => return cx.update(|_, cx| cx.open_url(&address)).is_ok(),
                Some(LinkTarget::File(targets)) => targets,
                None => return false,
            };
            let paths: Vec<_> = targets.iter().map(|(path, _)| workers::folder(path)).collect();
            let kinds = editors.update(cx, |editors, cx| workers::ask(editors.root(), |_| ReadPathKinds { paths }, cx));
            let Ok(kinds) = kinds else { return false };
            let kinds = kinds.await.unwrap_or_default();
            let Some(((path, place), kind)) = targets.into_iter().zip(kinds).find(|(_, kind)| kind.r#type != PathType::Missing) else {
                return false;
            };
            let followed = editors.update_in(cx, |editors, window, cx| {
                if kind.is_folder() {
                    return cx.emit(EditorAreaEvent::SelectInProject(path));
                }
                let range = jolt_lsp::types::Range::new(place, place);
                editors.navigate_to_target(&jolt_lsp::Target { path, range }, window, cx);
            });
            followed.is_ok()
        })
    }
}

/// `LspDocumentColorCache`.
pub(crate) fn colors(servers: WeakEntity<LanguageServers>, path: MachinePathBuf) -> ColorProvider {
    Rc::new(move |cx| {
        let answers = answers_of(&servers, &path, Client::document_colors, cx)?;
        Some(cx.spawn(async move |_| Some(answers.await?.into_iter().map(|(_, color)| (color.offset, color.rgba)).collect())))
    })
}

#[cfg(test)]
mod tests {
    use jolt_util::machine_path::MachinePath;
    use std::sync::{Arc, Mutex};

    use futures::executor::block_on;
    use gpui::TestAppContext;
    use jolt_lsp::{ClientConfig, DocumentationLayout};
    use serde_json::{Value, json};

    use super::*;

    /// A server's links to `targets`, each a line of its own.
    fn links_to(targets: &[String]) -> Vec<(Client, DocumentLink)> {
        let config = ClientConfig {
            name: "test".into(),
            roots: Vec::new(),
            documentation_layout: DocumentationLayout::SignatureFirst,
            saved_text_sources: Vec::new(),
            check_progress: None,
            formats_on_typing: false,
            switches_source_and_header: false,
            action_kinds: Vec::new(),
        };
        let sent = Arc::new(Mutex::new(Vec::new()));
        let outgoing = sent.clone();
        let client = Client::new(config, Box::new(|_| ()), Box::new(move |message| outgoing.lock().unwrap().push(message)));
        client.started(json!({"capabilities": {"documentLinkProvider": {}}}).to_string().as_bytes());
        let path = std::env::temp_dir().join("links");
        client.open(MachinePath::new(&path), "json", &"link\n".repeat(targets.len()).as_str().into());
        let asked = client.document_links(MachinePath::new(&path)).unwrap();
        let request: Value = serde_json::from_slice(sent.lock().unwrap().last().unwrap()).unwrap();
        let link = |(line, target)| {
            let place = |character: u32| json!({"line": line, "character": character});
            json!({"range": {"start": place(0), "end": place(4)}, "target": target})
        };
        let found: Vec<_> = targets.iter().enumerate().map(link).collect();
        client.received(json!({"id": request["id"], "result": found}).to_string().as_bytes());
        block_on(asked).unwrap().into_iter().map(|link| (client.clone(), link)).collect()
    }

    #[gpui::test]
    fn links_to_files_and_folders(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(folder.path()).unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("schema.json"), "{\n  \"a\": 1\n}\n").unwrap();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).unwrap());
        let area = cx.add_window(|_, cx| EditorArea::new(root.clone().into(), cx));
        let editors = area.root(cx).unwrap();
        let selected = Rc::new(RefCell::new(Vec::new()));
        let events = selected.clone();
        cx.update(|cx| {
            cx.subscribe(&editors, move |_, event: &EditorAreaEvent, _| {
                if let EditorAreaEvent::SelectInProject(path) = event {
                    events.borrow_mut().push(path.clone());
                }
            })
            .detach();
        });

        let uri = |name: &str| url_of(MachinePath::new(&root.join(name)));
        let targets = [uri("no.json"), uri("sub"), uri("schema.json") + "%23a", uri("schema.json") + "#2,3"];
        let links = Links {
            servers: WeakEntity::new_invalid(),
            editors: editors.downgrade(),
            path: root.join("links").into(),
            found: Rc::new(RefCell::new(links_to(&targets))),
        };
        let mut follow = |id: usize| {
            let followed = area.update(cx, |_, window, cx| links.open(id, window, cx)).unwrap();
            cx.run_until_parked();
            let followed = cx.foreground_executor().block_on(followed);
            (followed, editors.read_with(cx, |editors, _| editors.tab_paths()))
        };
        assert_eq!(follow(0), (false, Vec::new()));
        assert_eq!(follow(1), (true, Vec::new()));
        assert_eq!(*selected.borrow(), [root.join("sub")]);
        let schema = vec![MachinePathBuf::from(root.join("schema.json"))];
        assert_eq!(follow(2), (true, schema.clone()));
        assert_eq!(follow(3), (true, schema.clone()));
        let caret = editors.read_with(cx, |editors, cx| editors.cached_editor(&schema[0]).unwrap().read(cx).caret_offset());
        assert_eq!(caret, 4);
    }

    fn url_of(path: &jolt_util::machine_path::MachinePath) -> String {
        jolt_lsp::path_to_uri(path).unwrap().as_str().to_owned()
    }
}
