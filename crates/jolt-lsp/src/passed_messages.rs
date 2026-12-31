//! The messages between a server and the Jolts that use it, one after the other. This keeps what the next one has to know.

use std::collections::{BTreeMap, BTreeSet};

use lsp_types::notification::{self, Notification};
use lsp_types::request::{self, Request};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::json::to_vec;

/// `LspClientImpl.MAX_ERROR_OUTPUT_SIZE`.
const MAX_ERROR_OUTPUT: usize = 1024 * 1024;

#[derive(Default)]
pub(crate) struct PassedMessages {
    /// Requests of the user that the server hasn't answered. Each Jolt counts its own from 1, so the server gets other numbers.
    requests: BTreeMap<i64, Value>,
    last_number: i64,
    /// IDs and methods of the server's requests that the user hasn't answered.
    questions: Vec<(Value, String)>,
    /// The addresses of the files that are open.
    open_files: BTreeSet<String>,
    /// The last message with diagnostics for each file that has any.
    diagnostics: BTreeMap<String, Vec<u8>>,
    /// By its token, the start and the last report of each progress that hasn't ended.
    progress: BTreeMap<String, (Vec<u8>, Option<Vec<u8>>)>,
    error_output: String,
}

/// A message whose larger parts are copied without being read.
#[derive(Deserialize, Serialize)]
struct Message<'a> {
    #[serde(default = "version", skip_deserializing)]
    jsonrpc: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    method: Option<String>,
    #[serde(borrow, skip_serializing_if = "Option::is_none")]
    params: Option<&'a RawValue>,
    #[serde(borrow, skip_serializing_if = "Option::is_none")]
    result: Option<&'a RawValue>,
    #[serde(borrow, skip_serializing_if = "Option::is_none")]
    error: Option<&'a RawValue>,
}

fn version() -> &'static str {
    "2.0"
}

impl Message<'_> {
    fn with_id(self, id: Value) -> Vec<u8> {
        // `null` is read as none, but an answer needs one of the two.
        let null = serde_json::from_str("null").expect("it is JSON");
        let result = if self.method.is_none() && self.error.is_none() { self.result.or(Some(null)) } else { self.result };
        serde_json::to_vec(&Message { id: Some(id), result, ..self }).expect("it was JSON")
    }
}

#[derive(Deserialize)]
struct Params<P> {
    params: P,
}

/// None if they aren't what the protocol says. The other side gets the message anyway.
fn params<'a, P: Deserialize<'a>>(message: &'a [u8]) -> Option<P> {
    serde_json::from_slice::<Params<P>>(message).ok().map(|message| message.params)
}

#[derive(Deserialize)]
struct Document {
    uri: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DocumentParams {
    text_document: Document,
}

#[derive(Deserialize)]
struct DiagnosticsParams {
    uri: String,
    diagnostics: Vec<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct ProgressParams {
    token: Value,
    value: ProgressValue,
}

#[derive(Deserialize)]
struct ProgressValue {
    kind: Option<String>,
}

impl PassedMessages {
    /// A message of the user, as the server gets it; none if it isn't for the server any more.
    pub fn to_server(&mut self, message: Vec<u8>) -> serde_json::Result<Option<Vec<u8>>> {
        let read: Message = serde_json::from_slice(&message)?;
        match (read.method.as_deref(), &read.id) {
            (Some(_), Some(id)) => {
                self.last_number += 1;
                self.requests.insert(self.last_number, id.clone());
                Ok(Some(read.with_id(self.last_number.into())))
            }
            (None, Some(id)) => {
                let question = self.questions.iter().position(|(question, _)| question == id);
                Ok(question.map(|index| drop(self.questions.swap_remove(index))).map(|()| message))
            }
            (Some(notification::Cancel::METHOD), None) => {
                let theirs = params::<Value>(&message).map(|params| params["id"].clone());
                let number = self.requests.iter().find(|(_, id)| Some(*id) == theirs.as_ref()).map(|(number, _)| *number);
                Ok(number.map(cancel))
            }
            (Some(notification::DidOpenTextDocument::METHOD), None) => {
                self.open_files.extend(params::<DocumentParams>(&message).map(|params| params.text_document.uri));
                Ok(Some(message))
            }
            (Some(notification::DidCloseTextDocument::METHOD), None) => {
                if let Some(params) = params::<DocumentParams>(&message) {
                    self.open_files.remove(&params.text_document.uri);
                }
                Ok(Some(message))
            }
            _ => Ok(Some(message)),
        }
    }

    /// A message of the server, as the user gets it; none if it answers a request of an earlier user.
    pub fn from_server(&mut self, message: Vec<u8>) -> serde_json::Result<Option<Vec<u8>>> {
        let mut read: Message = serde_json::from_slice(&message)?;
        match (read.method.take(), read.id.take()) {
            (None, id) => {
                let request = id.as_ref().and_then(Value::as_i64).and_then(|number| self.requests.remove(&number));
                return Ok(request.map(|id| read.with_id(id)));
            }
            (Some(method), Some(id)) => self.questions.push((id, method)),
            (Some(method), None) if method == notification::PublishDiagnostics::METHOD => {
                if let Some(DiagnosticsParams { uri, diagnostics }) = params(&message) {
                    match diagnostics.is_empty() {
                        true => drop(self.diagnostics.remove(&uri)),
                        false => drop(self.diagnostics.insert(uri, message.clone())),
                    }
                }
            }
            (Some(method), None) if method == notification::Progress::METHOD => {
                if let Some(ProgressParams { token, value: ProgressValue { kind: Some(kind) } }) = params(&message) {
                    let token = token.to_string();
                    match kind.as_str() {
                        "begin" => drop(self.progress.insert(token, (message.clone(), None))),
                        "report" => {
                            if let Some((_, report)) = self.progress.get_mut(&token) {
                                *report = Some(message.clone());
                            }
                        }
                        "end" => drop(self.progress.remove(&token)),
                        _ => {}
                    }
                }
            }
            (Some(_), None) => {}
        }
        Ok(Some(message))
    }

    pub fn wrote_errors(&mut self, text: &str) {
        append_error_output(&mut self.error_output, text);
    }

    pub fn error_output(&self) -> &str {
        &self.error_output
    }

    /// The user is gone. Gives what the server is told about it: its requests are answered, those of the user cancelled, and the files
    /// closed, so that their text on the disk counts.
    pub fn leave(&mut self) -> Vec<Vec<u8>> {
        let answers = std::mem::take(&mut self.questions).into_iter().map(|(id, method)| answer_of_nobody(&id, &method));
        let cancels = std::mem::take(&mut self.requests).into_keys().map(cancel);
        let closes = std::mem::take(&mut self.open_files).into_iter().map(|uri| {
            let params = json!({"textDocument": {"uri": uri}});
            to_vec(&json!({"jsonrpc": "2.0", "method": notification::DidCloseTextDocument::METHOD, "params": params}))
        });
        answers.chain(cancels).chain(closes).collect()
    }

    /// The messages that tell another user what the server has said so far.
    pub fn known(&self) -> impl Iterator<Item = Vec<u8>> {
        // The versions are those that the texts had for an earlier user.
        let without_version = |message: &Vec<u8>| {
            let mut message: Value = serde_json::from_slice(message).ok()?;
            message.get_mut("params")?.as_object_mut()?.remove("version");
            Some(to_vec(&message))
        };
        let progress = self.progress.values().flat_map(|(start, report)| [Some(start), report.as_ref()]).flatten().cloned();
        self.diagnostics.values().filter_map(without_version).chain(progress)
    }
}

/// `appendServerErrorOutput`: keeps the end.
pub(crate) fn append_error_output(output: &mut String, text: &str) {
    output.push_str(text);
    let extra = output.len().saturating_sub(MAX_ERROR_OUTPUT);
    if extra > 0 {
        output.drain(..output.ceil_char_boundary(extra));
    }
}

fn cancel(number: i64) -> Vec<u8> {
    to_vec(&json!({"jsonrpc": "2.0", "method": notification::Cancel::METHOD, "params": {"id": number}}))
}

/// The answer to a request of the server while nobody uses it.
pub(crate) fn answer_of_nobody(id: &Value, method: &str) -> Vec<u8> {
    let result = match method {
        request::ApplyWorkspaceEdit::METHOD => json!({"applied": false}),
        request::ShowDocument::METHOD => json!({"success": false}),
        // It has asked to refresh something, or a question without an answer.
        _ => Value::Null,
    };
    to_vec(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(message: Vec<u8>) -> Value {
        serde_json::from_slice(&message).unwrap()
    }

    #[test]
    fn each_user_counts_from_1() {
        let mut passed = PassedMessages::default();
        let ask = json!({"jsonrpc": "2.0", "id": 1, "method": "textDocument/hover", "params": {"a": [1, "é"]}});
        assert_eq!(read(passed.to_server(to_vec(&ask)).unwrap().unwrap()), ask);
        assert_eq!(read(passed.leave().pop().unwrap())["params"], json!({"id": 1}));

        let sent = read(passed.to_server(to_vec(&ask)).unwrap().unwrap());
        assert_eq!((&sent["id"], &sent["params"]), (&json!(2), &ask["params"]));
        let answer = |id: i64, result: Value| to_vec(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
        assert_eq!(passed.from_server(answer(1, json!("of the first"))).unwrap(), None);
        assert_eq!(passed.from_server(answer(2, Value::Null)).unwrap(), Some(answer(1, Value::Null)));

        assert_eq!(read(passed.to_server(to_vec(&ask)).unwrap().unwrap())["id"], 3);
        let cancelling = json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"id": 1}});
        assert_eq!(read(passed.to_server(to_vec(&cancelling)).unwrap().unwrap())["params"]["id"], 3);
        let failed = json!({"jsonrpc": "2.0", "id": 3, "error": {"code": -32800, "message": "canceled"}});
        let told = read(passed.from_server(to_vec(&failed)).unwrap().unwrap());
        assert_eq!(told, json!({"jsonrpc": "2.0", "id": 1, "error": failed["error"]}));
        assert_eq!(passed.to_server(to_vec(&cancelling)).unwrap(), None);
    }

    #[test]
    fn what_the_server_is_told_when_the_user_leaves() {
        let mut passed = PassedMessages::default();
        let document = |method: &str, uri: &str| {
            to_vec(&json!({"jsonrpc": "2.0", "method": method, "params": {"textDocument": {"uri": uri, "version": 1}}}))
        };
        for (method, uri) in [("didOpen", "file:///a"), ("didOpen", "file:///b"), ("didChange", "file:///b"), ("didClose", "file:///a")] {
            let message = document(&format!("textDocument/{method}"), uri);
            assert_eq!(passed.to_server(message.clone()).unwrap(), Some(message));
        }
        for (id, method) in [("x", "workspace/applyEdit"), ("y", "workspace/semanticTokens/refresh"), ("z", "window/showDocument")] {
            let question = to_vec(&json!({"jsonrpc": "2.0", "id": id, "method": method}));
            assert_eq!(passed.from_server(question.clone()).unwrap(), Some(question));
        }
        let answer = to_vec(&json!({"jsonrpc": "2.0", "id": "x", "result": {"applied": true}}));
        assert_eq!(passed.to_server(answer.clone()).unwrap(), Some(answer.clone()));
        assert_eq!(passed.to_server(answer).unwrap(), None);

        let mut told: Vec<_> = passed.leave().into_iter().map(read).collect();
        let close = json!({"jsonrpc": "2.0", "method": "textDocument/didClose", "params": {"textDocument": {"uri": "file:///b"}}});
        assert_eq!(told.pop(), Some(close));
        told.sort_by_key(|answer| answer["id"].to_string());
        let answers =
            [json!({"jsonrpc": "2.0", "id": "y", "result": null}), json!({"jsonrpc": "2.0", "id": "z", "result": {"success": false}})];
        assert_eq!(told, answers);
        assert!(passed.leave().is_empty());
    }

    #[test]
    fn what_the_next_user_is_told() {
        let mut passed = PassedMessages::default();
        let mut say = |method: &str, params: Value| {
            let message = to_vec(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
            assert_eq!(passed.from_server(message.clone()).unwrap(), Some(message));
        };
        let found = |message: &str| json!([{"message": message}]);
        let mut publish = |uri: &str, diagnostics: Value| {
            say("textDocument/publishDiagnostics", json!({"uri": uri, "version": 7, "diagnostics": diagnostics}));
        };
        publish("file:///a", found("first"));
        publish("file:///a", found("second"));
        publish("file:///b", found("solved"));
        publish("file:///b", json!([]));
        let mut progress = |token: Value, kind: &str, message: &str| {
            say("$/progress", json!({"token": token, "value": {"kind": kind, "message": message}}));
        };
        progress(json!(1), "begin", "indexing");
        progress(json!("1"), "begin", "done");
        progress(json!(1), "report", "10 %");
        progress(json!(1), "report", "20 %");
        progress(json!("1"), "end", "");
        say("window/logMessage", json!({"type": 3, "message": "text"}));

        let known: Vec<_> = passed.known().map(read).map(|message| message["params"].clone()).collect();
        let expected = [
            json!({"uri": "file:///a", "diagnostics": found("second")}),
            json!({"token": 1, "value": {"kind": "begin", "message": "indexing"}}),
            json!({"token": 1, "value": {"kind": "report", "message": "20 %"}}),
        ];
        assert_eq!(known, expected);
    }
}
