// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lsp-impl/src/impl/features/folding/LspFoldingBuilder.kt.

//! What language servers say can be folded in a file.

use gpui::{App, AppContext as _, Task, WeakEntity};
use jolt_editor::{FoldingKind, FoldingProvider, FoldingRange};
use jolt_util::machine_path::MachinePathBuf;

use crate::language_servers::LanguageServers;

pub(crate) struct Ranges {
    pub servers: WeakEntity<LanguageServers>,
    pub path: MachinePathBuf,
}

impl FoldingProvider for Ranges {
    fn ranges(&self, cx: &mut App) -> Option<Task<Option<Vec<FoldingRange>>>> {
        let servers = self.servers.upgrade()?;
        let asked: Vec<_> = servers.read(cx).runs_of(&self.path).filter_map(|(_, client)| client.folding_ranges(&self.path)).collect();
        if asked.is_empty() {
            return None;
        }
        Some(cx.background_spawn(async move {
            let answers = futures::future::join_all(asked).await;
            if answers.iter().all(Option::is_none) {
                return None;
            }
            let shown = |found: jolt_lsp::FoldingRange| FoldingRange {
                range: found.range,
                kind: found.kind.map(|kind| match kind {
                    jolt_lsp::FoldingKind::Comment => FoldingKind::Comment,
                    jolt_lsp::FoldingKind::Imports => FoldingKind::Imports,
                    jolt_lsp::FoldingKind::Region => FoldingKind::Region { collapsed: false },
                }),
                placeholder: found.collapsed_text.map(Into::into),
            };
            Some(answers.into_iter().flatten().flatten().map(shown).collect())
        }))
    }
}
