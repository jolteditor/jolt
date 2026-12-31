// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/usages/LspSearchTargetsRule.kt
// - platform/lsp-impl/src/impl/features/usages/LspUsageSearcher.kt
// - platform/lang-impl/src/com/intellij/find/actions/SearchTarget2UsageTarget.kt
// - platform/lang-impl/src/com/intellij/find/findUsages/FindUsagesManager.java
// - platform/lang-impl/src/com/intellij/find/FindUtil.java

//! The usages of a name, as the language servers know them. The texts are those of a language with
//! its own support, which name what is looked for; those of a language server's in IntelliJ give
//! its place only.

use std::sync::Arc;

use futures::future::BoxFuture;
use gpui::{App, Entity, WeakEntity};
use jolt_editor::Editor;
use jolt_ui::popup_menu::ActionTexts;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::model::Target;
use crate::find_files::UsageScope;
use crate::language_servers::LanguageServers;

#[derive(Clone)]
pub(crate) struct LanguageUsages {
    pub servers: WeakEntity<LanguageServers>,
    /// The place asked about, which follows the changes of its file.
    pub path: MachinePathBuf,
    pub offset: usize,
    /// The word there.
    pub name: String,
    /// Where the usages count.
    pub scope: UsageScope,
    /// The place as `line:column`, both from 1.
    place: String,
    /// Places found already, and what they are (`FindUtil.showInUsageView`).
    found: Option<(Arc<Vec<jolt_lsp::Target>>, String)>,
}

impl LanguageUsages {
    /// The usages of the word at the caret.
    pub fn at_caret(servers: WeakEntity<LanguageServers>, path: &MachinePath, editor: &Entity<Editor>, cx: &App) -> Option<Self> {
        let editor = editor.read(cx);
        let (document, offset) = (editor.document(), editor.caret_offset());
        let name = jolt_lsp::word_at(document.rope(), offset)?;
        let (line, column) = document.position_of(offset);
        let place = format!("{}:{}", line + 1, column + 1);
        Some(Self { servers, path: path.to_owned(), offset, name, scope: UsageScope::project(), place, found: None })
    }

    pub fn in_scope(self, scope: UsageScope) -> Self {
        Self { scope, ..self }
    }

    /// `places` under the title given, instead of the usages.
    pub fn showing(self, places: Vec<jolt_lsp::Target>, title: String) -> Self {
        Self { found: Some((Arc::new(places), title)), scope: UsageScope::everywhere(), ..self }
    }

    fn message(key: &str, args: &[&str], cx: &App) -> String {
        ActionTexts::message("messages.FindBundle", key, args, cx).unwrap_or_default().to_string()
    }

    /// Whether it can be asked for in another scope, not being places found already.
    pub fn has_options(&self) -> bool {
        self.found.is_none()
    }

    /// `SearchTarget2UsageTarget.getLongDescriptiveName`.
    pub fn descriptive_name(&self, cx: &App) -> String {
        let args = [self.search_text(cx), self.scope.name.clone()];
        let args = args.each_ref().map(String::as_str);
        ActionTexts::message("messages.UsageViewBundle", "search.title.0.in.1", &args, cx).unwrap_or_default().to_string()
    }

    /// Whether a server that finds usages has the file open.
    pub fn can_run(&self, cx: &App) -> bool {
        self.found.is_none()
            && self.servers.upgrade().is_some_and(|servers| servers.read(cx).clients_of(&self.path).any(|client| client.finds_usages()))
    }

    /// `setTabText`.
    pub fn tab_text(&self, cx: &App) -> String {
        match &self.found {
            Some((_, title)) => title.clone(),
            None => Self::message("find.usages.of.element.in.scope.panel.title", &[&self.name, &self.scope.name], cx),
        }
    }

    /// `setCodeUsagesString`, with the scope's text.
    pub fn found_text(&self, _: &App) -> String {
        match &self.found {
            Some((_, title)) => title.clone(),
            // AnalysisBundle `find.usages.panel.title.usages`, UsageViewBundle `usage.view.results.node.scope.in`.
            None => format!("Usages in {}", self.scope.name),
        }
    }

    /// `setSearchString`, for a search that finds nothing.
    pub fn search_text(&self, cx: &App) -> String {
        Self::message("find.usages.of.element.tab.name", &["Usages", &self.name], cx)
    }

    /// What the usages are of (`SearchTarget2UsageTarget`).
    pub fn target(&self) -> Target {
        let file = self.path.file_name().unwrap_or_default().to_string_lossy();
        Target {
            path: Arc::new(self.path.clone()),
            offset: self.offset,
            name: self.name.clone(),
            location: Some(format!("{file}:{}", self.place)),
            folder: false,
            icon: crate::project_view::file_icon_for(&self.path),
        }
    }

    /// Asks the servers for the places, each once, those outside the scope too.
    pub fn ask(&self, cx: &App) -> BoxFuture<'static, Vec<jolt_lsp::Target>> {
        if let Some((places, _)) = &self.found {
            let places = places.to_vec();
            return Box::pin(async move { places });
        }
        let servers = self.servers.upgrade();
        let clients = servers.iter().flat_map(|servers| servers.read(cx).clients_of(&self.path));
        let asked: Vec<_> = clients.filter_map(|client| client.usages(&self.path, self.offset)).collect();
        let places = async move {
            let mut places: Vec<jolt_lsp::Target> = Vec::new();
            let mut several = false;
            for found in futures::future::join_all(asked).await {
                if several {
                    let more: Vec<_> = found.into_iter().filter(|place| !places.contains(place)).collect();
                    places.extend(more);
                } else {
                    places = found;
                }
                several = !places.is_empty();
            }
            places
        };
        Box::pin(places)
    }
}
