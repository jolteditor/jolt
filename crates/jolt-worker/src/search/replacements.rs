// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/find/replaceInProject/ReplaceInProjectManager.java.

//! What the matches of a search are replaced by.

use jolt_git::Progress;
use jolt_protocol::{FileReplacement, MalformedReplacement, PlanReplacements, PlannedReplacements};
use jolt_text::search::Search;

use super::texts::{Texts, hash};
use crate::path_buf;

/// One replacement for each file, from its first place to its last. A place that is no match any more has none
/// (`ReplaceInProjectManager.getStringToReplace` finds each again), and neither has one whose replacement is malformed.
pub fn plan(request: PlanReplacements, progress: &Progress) -> PlannedReplacements {
    let mut planned = PlannedReplacements { files: Vec::new(), malformed: Vec::new() };
    let Some(Ok(search)) = Search::new(&request.pattern.text, request.pattern.options) else { return planned };
    let texts = Texts::new(request.texts);
    let mut index = 0;
    for file in request.files {
        let first = index;
        index += file.places.len();
        if progress.is_cancelled() {
            break;
        }
        let Some(doc) = texts.load(&path_buf(&file.path)) else { continue };
        let hash = hash(&doc);
        let found = (file.hash != Some(hash)).then(|| search.find_all(&doc, usize::MAX));
        let replacer = search.replacer(&doc);
        let mut change: Option<FileReplacement> = None;
        for (place, range) in file.places.iter().enumerate() {
            let is_match = || found.as_ref().is_none_or(|found| found.binary_search(&(range.start, range.end)).is_ok());
            if range.is_empty() || !is_match() {
                continue;
            }
            let text = match replacer.replacement(range.start, range.end, &request.replacement) {
                Ok(Some(text)) => text,
                Ok(None) => continue,
                Err(message) => {
                    planned.malformed.push(MalformedReplacement { place: first + place, message });
                    continue;
                }
            };
            let change = change.get_or_insert_with(|| FileReplacement {
                path: file.path.clone(),
                hash,
                range: range.start..range.start,
                text: String::new(),
            });
            change.text.push_str(&doc.text(change.range.end, range.start));
            change.text.push_str(&text);
            change.range.end = range.end;
        }
        planned.files.extend(change);
    }
    planned
}
