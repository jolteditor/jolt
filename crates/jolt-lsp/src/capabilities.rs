// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lsp/src/api/LspClientCapabilities.kt.

//! What servers are told that Jolt can do.

use lsp_types::*;
use serde_json::json;

/// `createClientCapabilities`, for what Jolt has so far: servers act on what they read here.
pub(crate) fn client_capabilities() -> ClientCapabilities {
    let link_support = GotoCapability { dynamic_registration: Some(false), link_support: Some(true) };
    ClientCapabilities {
        workspace: Some(WorkspaceClientCapabilities {
            configuration: Some(true),
            workspace_folders: Some(true),
            apply_edit: Some(true),
            file_operations: Some(WorkspaceFileOperationsClientCapabilities {
                dynamic_registration: Some(false),
                will_rename: Some(true),
                ..WorkspaceFileOperationsClientCapabilities::default()
            }),
            did_change_watched_files: Some(DidChangeWatchedFilesClientCapabilities {
                dynamic_registration: Some(true),
                relative_pattern_support: Some(true),
            }),
            symbol: Some(WorkspaceSymbolClientCapabilities {
                symbol_kind: Some(SymbolKindCapability { value_set: Some(crate::workspace_symbols::KINDS.to_vec()) }),
                tag_support: Some(TagSupport { value_set: vec![SymbolTag::DEPRECATED] }),
                ..WorkspaceSymbolClientCapabilities::default()
            }),
            semantic_tokens: Some(SemanticTokensWorkspaceClientCapabilities { refresh_support: Some(true) }),
            inlay_hint: Some(InlayHintWorkspaceClientCapabilities { refresh_support: Some(true) }),
            code_lens: Some(CodeLensWorkspaceClientCapabilities { refresh_support: Some(true) }),
            workspace_edit: Some(WorkspaceEditClientCapabilities {
                document_changes: Some(true),
                resource_operations: Some(vec![
                    ResourceOperationKind::Create,
                    ResourceOperationKind::Rename,
                    ResourceOperationKind::Delete,
                ]),
                failure_handling: Some(FailureHandlingKind::Abort),
                ..WorkspaceEditClientCapabilities::default()
            }),
            ..WorkspaceClientCapabilities::default()
        }),
        text_document: Some(TextDocumentClientCapabilities {
            synchronization: Some(TextDocumentSyncClientCapabilities {
                dynamic_registration: Some(false),
                will_save: Some(false),
                will_save_wait_until: Some(false),
                did_save: Some(true),
            }),
            publish_diagnostics: Some(PublishDiagnosticsClientCapabilities {
                related_information: Some(true),
                tag_support: Some(TagSupport { value_set: vec![DiagnosticTag::UNNECESSARY, DiagnosticTag::DEPRECATED] }),
                version_support: Some(true),
                code_description_support: Some(true),
                data_support: Some(true),
            }),
            completion: Some(crate::completion::capabilities()),
            signature_help: Some(crate::signature_help::capabilities()),
            definition: Some(link_support),
            type_definition: Some(link_support),
            implementation: Some(link_support),
            references: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            document_highlight: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            document_symbol: Some(crate::document_symbols::capabilities()),
            document_link: Some(crate::document_links::capabilities()),
            color_provider: Some(DocumentColorClientCapabilities { dynamic_registration: Some(false) }),
            hover: Some(HoverClientCapabilities {
                dynamic_registration: Some(false),
                content_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
            }),
            code_action: Some(CodeActionClientCapabilities {
                dynamic_registration: Some(false),
                code_action_literal_support: Some(CodeActionLiteralSupport {
                    code_action_kind: CodeActionKindLiteralSupport {
                        value_set: [
                            CodeActionKind::EMPTY,
                            CodeActionKind::QUICKFIX,
                            CodeActionKind::REFACTOR,
                            CodeActionKind::REFACTOR_EXTRACT,
                            CodeActionKind::REFACTOR_INLINE,
                            CodeActionKind::REFACTOR_REWRITE,
                            CodeActionKind::SOURCE,
                        ]
                        .map(|kind| kind.as_str().to_string())
                        .to_vec(),
                    },
                }),
                is_preferred_support: Some(true),
                disabled_support: Some(true),
                data_support: Some(true),
                resolve_support: Some(CodeActionCapabilityResolveSupport { properties: vec!["edit".into(), "command".into()] }),
                honors_change_annotations: Some(false),
            }),
            semantic_tokens: Some(crate::semantic_tokens::capabilities()),
            inlay_hint: Some(crate::inlay_hints::capabilities()),
            code_lens: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            folding_range: Some(crate::folding_ranges::capabilities()),
            call_hierarchy: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            type_hierarchy: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            formatting: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            range_formatting: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            on_type_formatting: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            rename: Some(RenameClientCapabilities {
                dynamic_registration: Some(false),
                prepare_support: Some(true),
                prepare_support_default_behavior: Some(PrepareSupportDefaultBehavior::IDENTIFIER),
                honors_change_annotations: Some(false),
            }),
            ..TextDocumentClientCapabilities::default()
        }),
        window: Some(WindowClientCapabilities {
            work_done_progress: Some(true),
            show_document: Some(ShowDocumentClientCapabilities { support: true }),
            ..WindowClientCapabilities::default()
        }),
        general: Some(GeneralClientCapabilities {
            position_encodings: Some(vec![PositionEncodingKind::UTF16]),
            ..GeneralClientCapabilities::default()
        }),
        // rust-analyzer's own: edits that are snippets, and the commands it may use, without which it tells nothing about code.
        experimental: Some(json!({
            "snippetTextEdit": true,
            "commands": {"commands": [crate::code_lens::SHOW_REFERENCES, crate::code_lens::GO_TO_LOCATION]},
        })),
        ..ClientCapabilities::default()
    }
}
