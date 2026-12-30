// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/analysis-impl/src/com/intellij/codeInsight/template/impl/TemplateTextLexer.java.

//! The variables in the text of a live template.

/// A piece of a template's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    Variable(&'a str),
}

/// `TemplateTextLexer`: `$NAME$` is a variable and `$$` a dollar sign.
pub fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut found = Vec::new();
    let (mut rest, mut from) = (text, 0);
    while let Some(at) = rest[from..].find('$').map(|at| from + at) {
        let after = &rest[at + 1..];
        let name = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|end| after[*end..].starts_with('$'));
        let Some(name) = name else {
            from = at + 1;
            continue;
        };
        if at > 0 {
            found.push(Piece::Text(&rest[..at]));
        }
        found.push(if name == 0 { Piece::Text("$") } else { Piece::Variable(&after[..name]) });
        (rest, from) = (&after[name + 1..], 0);
    }
    if !rest.is_empty() {
        found.push(Piece::Text(rest));
    }
    found
}
