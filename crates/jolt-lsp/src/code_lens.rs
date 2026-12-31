// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/codeLens/CodeLensTitle.kt
// - platform/lsp-impl/src/impl/features/codeLens/LspCodeLensCache.kt
// - platform/lsp-impl/src/impl/features/codeLens/LspCodeVisionProvider.kt

//! What a server tells about the code of a file, such as how many implementations a trait has, with a command for a click
//! on it (`textDocument/codeLens`).

use std::ops::Range;
use std::sync::LazyLock;

use futures::StreamExt as _;
use jolt_util::machine_path::{Machine, MachinePath};
use lsp_types::*;
use serde_json::Value;

use crate::client::Client;
use crate::navigation::Links;
use crate::{Target, path_to_uri, to_range};

/// How many lenses are completed at a time.
const RESOLVED_AT_ONCE: usize = 8;

/// The commands for showing places, which clients run: rust-analyzer's, and VS Code's own that several servers use.
pub(crate) const SHOW_REFERENCES: &str = "rust-analyzer.showReferences";
pub(crate) const GO_TO_LOCATION: &str = "rust-analyzer.gotoLocation";
const EDITOR_SHOW_REFERENCES: &str = "editor.action.showReferences";

#[derive(Debug, Clone)]
pub struct CodeLens {
    pub range: Range<usize>,
    /// Its text, without the names of icons.
    pub text: String,
    command: Command,
    /// Where the places are that it shows.
    machine: Machine,
}

/// What a click on a lens does.
pub enum LensAction {
    /// Shows these places.
    Show(Vec<Target>),
    /// Has the server run a command.
    Run(Command),
}

impl CodeLens {
    fn new(lens: lsp_types::CodeLens, text: &ropey::Rope, machine: &Machine) -> Option<Self> {
        let command = lens.command.filter(|command| !command.title.is_empty())?;
        Some(Self { range: to_range(text, lens.range)?, text: without_icons(&command.title), command, machine: machine.clone() })
    }

    pub fn action(&self) -> LensAction {
        let arguments = self.command.arguments.as_deref().unwrap_or_default();
        let places = match self.command.command.as_str() {
            SHOW_REFERENCES | EDITOR_SHOW_REFERENCES => arguments.get(2),
            GO_TO_LOCATION => arguments.first(),
            _ => return LensAction::Run(self.command.clone()),
        };
        let places = match places.cloned().unwrap_or_default() {
            Value::Null => Value::Array(Vec::new()),
            Value::Object(place) => Value::Array(vec![place.into()]),
            places => places,
        };
        let places = serde_json::from_value::<GotoDefinitionResponse>(places);
        let places = places.inspect_err(|error| log::warn!("{}: {error}", self.command.command));
        let none = GotoDefinitionResponse::Array(Vec::new());
        LensAction::Show(Links::new(places.unwrap_or(none), &ropey::Rope::new(), &self.machine).into_targets())
    }
}

/// `parseCodeLensTitle`: without VS Code's `$(icon)`s, unless there is nothing else.
fn without_icons(title: &str) -> String {
    static ICON: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\$\([\w-]+\) ?").expect("a valid pattern"));
    if !title.contains("$(") {
        return title.to_owned();
    }
    match ICON.replace_all(title, "").trim() {
        "" => title.to_owned(),
        text => text.to_owned(),
    }
}

impl Client {
    /// Asks for all there is to tell about an open file's code; the answer has none if the server can't say now.
    pub fn code_lenses(&self, path: &MachinePath) -> Option<impl Future<Output = Option<Vec<CodeLens>>> + Send + use<>> {
        let completes = self.capabilities().code_lens_provider?.resolve_provider == Some(true);
        let text = self.text(path)?;
        let response = self.request::<request::CodeLensRequest>(CodeLensParams {
            text_document: TextDocumentIdentifier::new(path_to_uri(path).ok()?),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        });
        let client = self.clone();
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("code lenses: {error}")).ok()?;
            let complete = async |lens: lsp_types::CodeLens| {
                if lens.command.is_some() || !completes {
                    return lens;
                }
                let completed = client.request::<request::CodeLensResolve>(lens.clone()).await;
                completed.inspect_err(|error| log::debug!("code lens: {error}")).unwrap_or(lens)
            };
            let found = futures::stream::iter(found.unwrap_or_default()).map(complete).buffered(RESOLVED_AT_ONCE);
            let found: Vec<_> = found.collect().await;
            Some(found.into_iter().filter_map(|lens| CodeLens::new(lens, &text, &client.machine())).collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn range(line: u32) -> Value {
        json!({"start": {"line": line, "character": 0}, "end": {"line": line, "character": 2}})
    }

    fn lens(command: Value) -> Option<CodeLens> {
        CodeLens::new(serde_json::from_value(json!({"range": range(0), "command": command})).unwrap(), &"ab\ncd\n".into(), &Machine::Local)
    }

    #[test]
    fn titles_lose_their_icons() {
        assert_eq!(without_icons("$(play) Run | $(debug-alt)Debug"), "Run | Debug");
        assert_eq!(without_icons("costs $(5"), "costs $(5");
        assert_eq!(without_icons("$(play)"), "$(play)");
    }

    #[test]
    fn a_lens_shows_places_or_runs_a_command() {
        let place = json!({"uri": "file:///a.rs", "range": range(4)});
        let shown =
            |command: &str, arguments: Value| match lens(json!({"title": "2 references", "command": command, "arguments": arguments}))
                .unwrap()
                .action()
            {
                LensAction::Show(targets) => Some(targets.into_iter().map(|target| target.range.start.line).collect::<Vec<_>>()),
                LensAction::Run(_) => None,
            };
        let position = json!({"line": 0, "character": 0});
        assert_eq!(shown(SHOW_REFERENCES, json!(["file:///a.rs", position, [place, place]])), Some(vec![4, 4]));
        assert_eq!(shown(EDITOR_SHOW_REFERENCES, json!(["file:///a.rs", position])), Some(vec![]));
        let link = json!({"targetUri": "file:///a.rs", "targetRange": range(3), "targetSelectionRange": range(3)});
        assert_eq!(shown(GO_TO_LOCATION, json!([link])), Some(vec![3]));
        assert_eq!(shown("gopls.generate", json!([])), None);
        assert!(lens(Value::Null).is_none());
        assert_eq!(lens(json!({"title": "x", "command": ""})).unwrap().range, 0..2);
    }
}
