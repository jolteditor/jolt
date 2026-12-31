// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/completion/LspCompletionContributor.kt
// - platform/lsp-impl/src/impl/features/completion/LspCompletionObject.kt
// - platform/lsp-impl/src/impl/features/completion/LspCompletionUtil.kt
// - platform/lsp-impl/src/impl/features/completion/LspCompletionItemInsertHandler.kt
// - platform/lsp/src/api/customization/LspCompletionCustomizer.kt

//! What a server suggests to type at a place (`textDocument/completion`).

use std::ops::Range;

use jolt_util::machine_path::MachinePath;
use lsp_types::*;
use ropey::Rope;
use serde::Deserialize;
use serde_json::Value;

use crate::client::Client;
use crate::workspace_edit::text_edits;
use crate::{Documentation, DocumentationLayout, path_to_uri, to_position, to_range};

/// The request with its answer as it comes: `lsp_types` drops the list's `itemDefaults`.
enum CompletionRequest {}

impl request::Request for CompletionRequest {
    type Params = CompletionParams;
    type Result = Option<Value>;
    const METHOD: &'static str = "textDocument/completion";
}

/// The suggestions for a place.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Suggestions {
    pub items: Vec<Suggestion>,
    /// Typing on needs new suggestions (`isIncomplete`).
    pub is_incomplete: bool,
}

/// A suggestion, with its places counted from the one asked about.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    /// How many characters before the place it replaces, if the server says so.
    pub before: Option<usize>,
    /// How many characters after the place it replaces when inserted, and when it replaces.
    pub after: (usize, usize),
    /// What goes there, with placeholders if it `is_snippet`.
    pub text: String,
    pub is_snippet: bool,
    item: CompletionItem,
}

/// What is known of a suggestion only when it is asked for (`completionItem/resolve`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SuggestionDetails {
    pub documentation: Documentation,
    /// Edits elsewhere, such as an import, in order.
    pub edits: Vec<(Range<usize>, String)>,
    pub command: Option<Command>,
}

impl Suggestion {
    pub fn label(&self) -> &str {
        &self.item.label
    }

    /// The text that what is typed is compared to (`getMatchString`).
    pub fn match_text(&self) -> &str {
        self.item.filter_text.as_deref().unwrap_or(&self.item.label)
    }

    /// `getTailText`.
    pub fn tail(&self) -> Option<&str> {
        self.item.label_details.as_ref()?.detail.as_deref()
    }

    /// `getTypeText`.
    pub fn type_text(&self) -> Option<&str> {
        let details = self.item.label_details.as_ref();
        // gopls's detail repeats the signature that the tail shows, which IntelliJ then shows twice.
        let is_shown = |detail: &&str| self.tail().is_some_and(|tail| !tail.is_empty() && detail.ends_with(tail));
        details.and_then(|details| details.description.as_deref()).or(self.item.detail.as_deref().filter(|detail| !is_shown(detail)))
    }

    pub fn kind(&self) -> Option<CompletionItemKind> {
        self.item.kind
    }

    pub fn sort_text(&self) -> Option<&str> {
        self.item.sort_text.as_deref()
    }

    pub fn is_deprecated(&self) -> bool {
        self.item.deprecated == Some(true) || self.item.tags.as_ref().is_some_and(|tags| tags.contains(&CompletionItemTag::DEPRECATED))
    }
}

impl Client {
    fn completion_options(&self) -> Option<CompletionOptions> {
        self.capabilities().completion_provider
    }

    /// Whether typing `character` asks for suggestions (`LspAutoPopupTypedHandler`).
    pub fn suggests_after(&self, character: char) -> bool {
        self.completion_options()
            .and_then(|options| options.trigger_characters)
            .is_some_and(|characters| characters.iter().any(|trigger| trigger.chars().eq([character])))
    }

    /// Asks for suggestions at `offset` of an open file. `typed` tells that typing asks, not the user.
    pub fn suggestions(&self, path: &MachinePath, offset: usize, typed: bool) -> Option<impl Future<Output = Suggestions> + Send + use<>> {
        self.completion_options()?;
        let text = self.text(path)?;
        let offset = offset.min(text.len_chars());
        let trigger = offset.checked_sub(1).map(|before| text.char(before)).filter(|before| typed && self.suggests_after(*before));
        let context = CompletionContext {
            trigger_kind: if trigger.is_some() { CompletionTriggerKind::TRIGGER_CHARACTER } else { CompletionTriggerKind::INVOKED },
            trigger_character: trigger.map(String::from),
        };
        let response = self.request::<CompletionRequest>(CompletionParams {
            text_document_position: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(path_to_uri(path).ok()?),
                to_position(&text, offset),
            ),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: Some(context),
        });
        Some(async move {
            let found = response.await.inspect_err(|error| log::debug!("completion: {error}")).ok().flatten();
            found.map(|found| suggestions(found, &text, offset)).unwrap_or_default()
        })
    }

    /// Asks for the rest of what the server knows of a suggestion for the text as it is now.
    pub fn suggestion_details(
        &self,
        path: &MachinePath,
        suggestion: &Suggestion,
    ) -> Option<impl Future<Output = SuggestionDetails> + Send + use<>> {
        let text = self.text(path)?;
        let resolves = self.completion_options().is_some_and(|options| options.resolve_provider == Some(true));
        let asked = resolves.then(|| self.request::<request::ResolveCompletionItem>(suggestion.item.clone()));
        let item = suggestion.item.clone();
        let layout = self.config().documentation_layout;
        Some(async move {
            let resolved = match asked {
                Some(asked) => asked.await.inspect_err(|error| log::debug!("completionItem/resolve: {error}")).unwrap_or(item),
                None => item,
            };
            details(resolved, &text, layout)
        })
    }
}

fn details(item: CompletionItem, text: &Rope, layout: DocumentationLayout) -> SuggestionDetails {
    let contents = match item.documentation {
        Some(lsp_types::Documentation::String(value)) => Some(MarkupContent { kind: MarkupKind::PlainText, value }),
        Some(lsp_types::Documentation::MarkupContent(contents)) => Some(contents),
        None => None,
    };
    let documentation = contents.map(|contents| Documentation::new(HoverContents::Markup(contents), layout)).unwrap_or_default();
    let edits = item.additional_text_edits.and_then(|edits| text_edits(text, &edits)).unwrap_or_default();
    SuggestionDetails { documentation, edits, command: item.command }
}

/// The parts of a list that apply to its items (`CompletionItemDefaults`).
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ItemDefaults {
    edit_range: Option<EditRange>,
    insert_text_format: Option<InsertTextFormat>,
    data: Option<Value>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(untagged)]
enum EditRange {
    Both { insert: lsp_types::Range, replace: lsp_types::Range },
    One(lsp_types::Range),
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct List {
    is_incomplete: bool,
    item_defaults: ItemDefaults,
    items: Vec<Value>,
}

fn suggestions(found: Value, text: &Rope, offset: usize) -> Suggestions {
    let list = match found {
        Value::Array(items) => List { items, ..List::default() },
        found => serde_json::from_value(found).inspect_err(|error| log::warn!("completion: {error}")).unwrap_or_default(),
    };
    let items = list.items.into_iter().filter_map(|item| {
        let edit_text = item.get("textEditText").and_then(Value::as_str).map(str::to_owned);
        let item = serde_json::from_value(item).inspect_err(|error| log::warn!("completion: {error}")).ok()?;
        Some(suggestion(with_defaults(item, edit_text, &list.item_defaults), text, offset))
    });
    Suggestions { items: items.collect(), is_incomplete: list.is_incomplete }
}

/// `applyItemDefaults`.
fn with_defaults(mut item: CompletionItem, edit_text: Option<String>, defaults: &ItemDefaults) -> CompletionItem {
    if let (None, Some(range)) = (&item.text_edit, defaults.edit_range) {
        let new_text = edit_text.unwrap_or_else(|| item.label.clone());
        item.text_edit = Some(match range {
            EditRange::One(range) => CompletionTextEdit::Edit(TextEdit::new(range, new_text)),
            EditRange::Both { insert, replace } => CompletionTextEdit::InsertAndReplace(InsertReplaceEdit { new_text, insert, replace }),
        });
    }
    item.insert_text_format = item.insert_text_format.or(defaults.insert_text_format);
    item.data = item.data.or_else(|| defaults.data.clone());
    item
}

fn suggestion(item: CompletionItem, text: &Rope, offset: usize) -> Suggestion {
    let (new_text, ranges) = match &item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => (Some(&edit.new_text), Some((edit.range, edit.range))),
        Some(CompletionTextEdit::InsertAndReplace(edit)) => (Some(&edit.new_text), Some((edit.insert, edit.replace))),
        None => (None, None),
    };
    // `getCompletionPrefix`: one that doesn't enclose the place, on its line, is not used.
    let around = |range| {
        to_range(text, range)
            .filter(|range| (range.start..=range.end).contains(&offset) && text.char_to_line(range.start) == text.char_to_line(offset))
    };
    let places = ranges.and_then(|(insert, replace)| Some((around(insert)?, around(replace)?)));
    Suggestion {
        before: places.as_ref().map(|(insert, _)| offset - insert.start),
        after: places.map_or((0, 0), |(insert, replace)| (insert.end - offset, replace.end - offset)),
        text: new_text.or(item.insert_text.as_ref()).unwrap_or(&item.label).replace("\r\n", "\n"),
        is_snippet: item.insert_text_format == Some(InsertTextFormat::SNIPPET),
        item,
    }
}

/// `LspClientCapabilities`' part for completion.
pub(crate) fn capabilities() -> CompletionClientCapabilities {
    CompletionClientCapabilities {
        dynamic_registration: Some(false),
        completion_item: Some(CompletionItemCapability {
            snippet_support: Some(true),
            documentation_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
            deprecated_support: Some(true),
            tag_support: Some(TagSupport { value_set: vec![CompletionItemTag::DEPRECATED] }),
            insert_replace_support: Some(true),
            // More than IntelliJ's documentation: rust-analyzer suggests what needs an import only to
            // those who ask for the edits later.
            resolve_support: Some(CompletionItemCapabilityResolveSupport {
                properties: ["documentation", "additionalTextEdits", "command"].map(str::to_owned).to_vec(),
            }),
            insert_text_mode_support: Some(InsertTextModeSupport { value_set: vec![InsertTextMode::AS_IS] }),
            label_details_support: Some(true),
            ..CompletionItemCapability::default()
        }),
        completion_item_kind: Some(CompletionItemKindCapability {
            value_set: serde_json::from_value((1..=25).collect::<Vec<_>>().into()).ok(),
        }),
        context_support: Some(true),
        insert_text_mode: Some(InsertTextMode::AS_IS),
        completion_list: Some(CompletionListCapability {
            item_defaults: Some(["editRange", "insertTextFormat", "data"].map(str::to_owned).to_vec()),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn range(start: u32, end: u32) -> Value {
        json!({"start": {"line": 1, "character": start}, "end": {"line": 1, "character": end}})
    }

    #[test]
    fn items_and_their_places() {
        let text = Rope::from_str("x\n\u{1F600}.abcd\n");
        // After "ab"; the emoji is two units.
        let offset = 6;
        let found = suggestions(
            json!({"isIncomplete": true, "items": [
                {"label": "abc(…)", "filterText": "abc", "insertTextFormat": 2, "kind": 2, "sortText": "1",
                 "labelDetails": {"detail": "(use x)", "description": "fn()"}, "detail": "other",
                 "textEdit": {"newText": "abc($0)", "insert": range(3, 5), "replace": range(3, 7)}},
                {"label": "plain", "insertText": "plain()", "detail": "type", "tags": [1]},
                {"label": "elsewhere", "textEdit": {"newText": "e", "range": range(0, 1)}},
                {"no": "label"},
            ]}),
            &text,
            offset,
        );
        assert!(found.is_incomplete);
        let [method, plain, elsewhere] = &found.items[..] else { panic!("{found:?}") };
        assert_eq!((method.before, method.after, method.text.as_str(), method.is_snippet), (Some(2), (0, 2), "abc($0)", true));
        assert_eq!((method.match_text(), method.tail(), method.type_text()), ("abc", Some("(use x)"), Some("fn()")));
        assert_eq!((plain.before, plain.text.as_str(), plain.type_text(), plain.is_deprecated()), (None, "plain()", Some("type"), true));
        assert_eq!((elsewhere.before, elsewhere.text.as_str()), (None, "e"));
    }

    #[test]
    fn a_lists_defaults() {
        let text = Rope::from_str("x\nab");
        let found = json!({
            "itemDefaults": {"editRange": {"insert": range(0, 2), "replace": range(0, 2)}, "insertTextFormat": 2, "data": 7},
            "items": [{"label": "abc"}, {"label": "abd", "textEditText": "abd()", "insertTextFormat": 1, "data": 8}],
        });
        let found = suggestions(found, &text, 4).items;
        assert_eq!(
            (found[0].before, found[0].text.as_str(), found[0].is_snippet, &found[0].item.data),
            (Some(2), "abc", true, &Some(json!(7)))
        );
        assert_eq!((found[1].text.as_str(), found[1].is_snippet, &found[1].item.data), ("abd()", false, &Some(json!(8))));
    }

    #[test]
    fn details_have_the_edits_in_order() {
        let text = Rope::from_str("a\nb\n");
        let item = json!({"label": "x", "documentation": "plain *text*", "additionalTextEdits": [
            {"range": range(0, 0), "newText": "2"},
            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "1"},
        ]});
        let found = details(serde_json::from_value(item).unwrap(), &text, DocumentationLayout::SignatureFirst);
        assert_eq!(found.documentation.description, "plain *text*");
        assert!(!found.documentation.markdown);
        assert_eq!(found.edits, [(0..0, "1".into()), (2..2, "2".into())]);
    }
}
