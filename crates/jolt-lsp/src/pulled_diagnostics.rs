// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/lsp-impl/src/impl/features/highlighting/LspPullDiagnosticsCache.kt.

//! The problems that a server tells of only when asked (`textDocument/diagnostic`).

use jolt_util::machine_path::MachinePath;
use lsp_types::request::{DocumentDiagnosticRequest, Request};
use lsp_types::{
    DiagnosticOptions, DiagnosticServerCapabilities, DocumentDiagnosticReport, DocumentDiagnosticReportResult, TextDocumentIdentifier,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::{Client, Event, Failure};
use crate::uri::uri_of;

/// The protocol's `ContentModified` and `ServerCancelled`: the server would answer if asked again.
const ASK_AGAIN: [i64; 2] = [-32801, -32802];

/// `DocumentDiagnosticParams`, whose type in `lsp_types` says `null` for what isn't there, which the protocol doesn't allow.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Params {
    text_document: TextDocumentIdentifier,
    #[serde(skip_serializing_if = "Option::is_none")]
    identifier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_result_id: Option<String>,
}

pub(crate) enum PullDiagnostics {}

impl Request for PullDiagnostics {
    type Params = Params;
    type Result = DocumentDiagnosticReportResult;
    const METHOD: &'static str = DocumentDiagnosticRequest::METHOD;
}

/// What came of asking for a file's problems.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pulled {
    /// The client has them, and has told so.
    Received,
    /// They are of a text that has changed, or the server was busy with something else: ask again.
    Outdated,
    Failed,
}

/// Adds to the client's capabilities what `lsp_types` lacks or misspells.
pub(crate) fn add_capabilities(capabilities: &mut Value) {
    capabilities["textDocument"]["diagnostic"] = json!({
        "dynamicRegistration": false,
        "relatedDocumentSupport": false,
        "relatedInformation": true,
        "tagSupport": {"valueSet": [1, 2]},
        "codeDescriptionSupport": true,
        "dataSupport": true,
    });
    // The protocol's name, and the one that servers built with `lsp_types` look for.
    for name in ["diagnostics", "diagnostic"] {
        capabilities["workspace"][name] = json!({"refreshSupport": true});
    }
}

impl Client {
    fn diagnostic_options(&self) -> Option<DiagnosticOptions> {
        Some(match self.shared().capabilities.diagnostic_provider.clone()? {
            DiagnosticServerCapabilities::Options(options) => options,
            DiagnosticServerCapabilities::RegistrationOptions(options) => options.diagnostic_options,
        })
    }

    /// Whether the server is to be asked for problems (`supportsPullDiagnostics`).
    pub fn is_asked_for_diagnostics(&self) -> bool {
        self.diagnostic_options().is_some()
    }

    /// Whether a change in a file may change the problems of others, which the server doesn't tell.
    pub fn diagnostics_depend_on_other_files(&self) -> bool {
        self.diagnostic_options().is_some_and(|options| options.inter_file_dependencies)
    }

    /// Asks for the problems of an open file, if the server is to be asked. They come as those that a server tells by itself.
    pub fn pull_diagnostics(&self, path: &MachinePath) -> Option<impl Future<Output = Pulled> + Send + use<>> {
        let options = self.diagnostic_options()?;
        let (version, previous_result_id) = self.with_document(path, |document| (document.version, document.result_id.clone()))?;
        let text_document = TextDocumentIdentifier::new(uri_of(path)?);
        let response = self.request::<PullDiagnostics>(Params { text_document, identifier: options.identifier, previous_result_id });
        let (client, path) = (self.clone(), path.to_path_buf());
        Some(async move {
            let report = match response.await {
                Ok(DocumentDiagnosticReportResult::Report(report)) => report,
                // Part of an answer, which only comes to those who ask for parts.
                Ok(DocumentDiagnosticReportResult::Partial(_)) => return Pulled::Failed,
                Err(Failure::Server { code, .. }) if ASK_AGAIN.contains(&code) => return Pulled::Outdated,
                Err(error) => {
                    log::debug!("{client}: no diagnostics of {}: {error}", path.display());
                    return Pulled::Failed;
                }
            };
            {
                let mut shared = client.shared();
                let Some(document) = shared.documents.get_mut(&path) else { return Pulled::Failed };
                if document.version != version {
                    return Pulled::Outdated;
                }
                match report {
                    DocumentDiagnosticReport::Full(report) => {
                        let report = report.full_document_diagnostic_report;
                        document.diagnostics_pulled(Some(report.items), report.result_id);
                    }
                    DocumentDiagnosticReport::Unchanged(report) => {
                        document.diagnostics_pulled(None, Some(report.unchanged_document_diagnostic_report.result_id));
                    }
                }
            }
            client.emit(Event::Diagnostics(path));
            Pulled::Received
        })
    }

    /// Makes the server tell all of a file's problems the next time, also if it would say that they are the same
    /// (`forceFullRepull`).
    pub fn forget_pulled(&self, path: &MachinePath) {
        if let Some(document) = self.shared().documents.get_mut(path) {
            document.result_id = None;
        }
    }
}
