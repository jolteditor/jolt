// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lsp-impl/src/impl/features/highlighting/LspSemanticTokensCache.kt.

//! Colors over those of the syntax.

use crate::Span;

/// `spans` with `names` in their place, except those that start in a span that stays.
pub fn laid_over<'a>(spans: Vec<Span>, names: impl Iterator<Item = &'a Span>, stays: impl Fn(&Span, &Span) -> bool) -> Vec<Span> {
    let mut result = Vec::with_capacity(spans.len());
    let mut spans = std::collections::VecDeque::from(spans);
    for name in names {
        let under = spans.iter().find(|span| span.range.end > name.range.start);
        if under.is_some_and(|span| span.range.start <= name.range.start && stays(span, name)) {
            continue;
        }
        while let Some(span) = spans.pop_front_if(|span| span.range.start < name.range.end) {
            if span.range.start < name.range.start {
                result.push(Span { range: span.range.start..span.range.end.min(name.range.start), ..span.clone() });
            }
            if span.range.end > name.range.end {
                spans.push_front(Span { range: name.range.end..span.range.end, ..span });
                break;
            }
        }
        result.push(name.clone());
    }
    result.extend(spans);
    result
}
