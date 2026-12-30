// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/usageView/src/com/intellij/usages/impl/rules/UsageType.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/UsageTypeGroupingRule.java

//! What a usage is, by the text it is in.

use std::ops::Range;

use crate::document::Document;

/// `UsageType`, those plain text searches tell apart (`UsageTypeGroupingRule.getUsageType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UsageKind {
    Unclassified,
    Comment,
    Literal,
}

impl UsageKind {
    /// UsageViewBundle `usage.type.unclassified`, `usage.type.comment` and
    /// `usage.type.string.constant`.
    pub fn text(self) -> &'static str {
        match self {
            Self::Unclassified => "Unclassified",
            Self::Comment => "Usage in comments",
            Self::Literal => "Usage in string constants",
        }
    }
}

/// `UsageTypeGroupingRule.getUsageType` from the text's highlighting: a comment's or a string's
/// when all of it is.
pub fn kind_of(doc: &Document, range: Range<usize>) -> UsageKind {
    let mut at = range.start;
    let mut kinds = Vec::new();
    for span in doc.highlights(range.clone()) {
        if span.range.start > at && !doc.text(at, span.range.start).trim().is_empty() {
            return UsageKind::Unclassified;
        }
        at = at.max(span.range.end);
        kinds.push(match () {
            () if jolt_syntax::is_comment(span.keys) => UsageKind::Comment,
            () if jolt_syntax::is_string(span.keys) => UsageKind::Literal,
            () => return UsageKind::Unclassified,
        });
    }
    if at < range.end && !doc.text(at, range.end).trim().is_empty() {
        return UsageKind::Unclassified;
    }
    match kinds.first() {
        Some(first) if kinds.iter().all(|kind| kind == first) => *first,
        _ => UsageKind::Unclassified,
    }
}
