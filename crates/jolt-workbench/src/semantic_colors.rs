// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp/src/api/customization/LspSemanticTokensCustomizer.kt
// - java/java-frontback-psi-impl/src/com/intellij/ide/highlighter/JavaHighlightingColors.java (type parameters)

//! The color scheme keys for what language servers say names are.

use gpui::{App, AppContext as _, Task, WeakEntity};
use jolt_editor::SemanticProvider;
use jolt_syntax::{Keys, Span};
use jolt_util::machine_path::MachinePathBuf;

use crate::language_servers::LanguageServers;

/// The names in a file.
pub(crate) struct Names {
    pub servers: WeakEntity<LanguageServers>,
    pub path: MachinePathBuf,
}

/// The keys of a token, or none to leave it to the syntax: words, texts and signs, whose colors are there at once.
/// The types and modifiers beyond the protocol's are rust-analyzer's and clangd's.
///
/// It differs from `getTextAttributesKey`, which colors calls as declarations, and leaves structures, type
/// parameters, constants and variables that change plain.
fn keys(kind: &str, modifiers: &[&str]) -> Option<Keys> {
    const IDENTIFIER: &str = "DEFAULT_IDENTIFIER";
    let is = |modifier: &str| modifiers.contains(&modifier);
    let is_global = is("globalScope") || is("fileScope");
    // `int` and `nil` in Go, which are colored as words of the language. So is `auto` in C++, which clangd marks as the type.
    if is("defaultLibrary") && matches!(kind, "type" | "variable") && !is_global || is("deduced") {
        return None;
    }
    let declared = is("declaration") || is("definition");
    // Links and code in documentation comments, which keep the comment's color.
    if is("documentation") || is("injected") {
        return None;
    }
    Some(match kind {
        // Plain in the syntax too, but for those that gopls finds in the texts of imports, which stay texts.
        "namespace" => return None,
        "event" => &[IDENTIFIER],
        "class" | "enum" | "struct" | "type" | "typeAlias" | "union" if declared => &["DEFAULT_CLASS_NAME", IDENTIFIER],
        "class" | "enum" | "struct" | "type" | "typeAlias" | "union" => &["DEFAULT_CLASS_REFERENCE", IDENTIFIER],
        "interface" => &["DEFAULT_INTERFACE_NAME", IDENTIFIER],
        "typeParameter" => &["TYPE_PARAMETER_NAME_ATTRIBUTES", IDENTIFIER],
        "parameter" if is("mutable") => &["DEFAULT_REASSIGNED_PARAMETER", "DEFAULT_PARAMETER", IDENTIFIER],
        "parameter" => &["DEFAULT_PARAMETER", IDENTIFIER],
        // gopls has no kind for constants. In TypeScript and C++, a function's own variables are often `const`, but no constants.
        "variable" if is("readonly") && !is("local") && !is("functionScope") => &["DEFAULT_CONSTANT", IDENTIFIER],
        "variable" if is_global => &["DEFAULT_GLOBAL_VARIABLE", IDENTIFIER],
        "variable" if is("mutable") => &["DEFAULT_REASSIGNED_LOCAL_VARIABLE", "DEFAULT_LOCAL_VARIABLE", IDENTIFIER],
        "variable" => &["DEFAULT_LOCAL_VARIABLE", IDENTIFIER],
        "const" | "constParameter" | "static" => &["DEFAULT_CONSTANT", IDENTIFIER],
        "property" | "enumMember" if is("static") => &["DEFAULT_STATIC_FIELD", IDENTIFIER],
        "property" | "enumMember" => &["DEFAULT_INSTANCE_FIELD", IDENTIFIER],
        "function" | "method" if declared => &["DEFAULT_FUNCTION_DECLARATION", IDENTIFIER],
        "function" | "method" => &["DEFAULT_FUNCTION_CALL", IDENTIFIER],
        "concept" => &["DEFAULT_INTERFACE_NAME", IDENTIFIER],
        // What the preprocessor leaves out.
        "comment" if modifiers.is_empty() => &["DEFAULT_LINE_COMMENT"],
        "attribute" | "builtinAttribute" | "decorator" | "derive" | "deriveHelper" => &["DEFAULT_METADATA"],
        _ => return None,
    })
}

impl SemanticProvider for Names {
    fn names(&self, cx: &mut App) -> Option<Task<Option<Vec<Span>>>> {
        let servers = self.servers.upgrade()?;
        let language = jolt_syntax::Language::for_path(&self.path).map_or("", |language| language.name);
        let asked = servers.read(cx).runs_of(&self.path).find_map(|(_, client)| client.semantic_tokens(&self.path, keys))?;
        Some(cx.background_spawn(async move {
            Some(asked.await?.into_iter().map(|(range, keys)| Span::new(range, jolt_syntax::of_language(language, keys))).collect())
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_have_colors_and_words_have_not() {
        let first = |kind, modifiers: &[&str]| keys(kind, modifiers).map(|keys| keys[0]);
        assert_eq!(first("variable", &["declaration", "mutable"]), Some("DEFAULT_REASSIGNED_LOCAL_VARIABLE"));
        assert_eq!(first("function", &["declaration", "public"]), Some("DEFAULT_FUNCTION_DECLARATION"));
        assert_eq!(first("function", &["public"]), Some("DEFAULT_FUNCTION_CALL"));
        assert_eq!(first("struct", &["documentation"]), None);
        assert_eq!(first("keyword", &[]), None);
        assert_eq!(first("variable", &["readonly"]), Some("DEFAULT_CONSTANT"));
        assert_eq!(first("variable", &["readonly", "defaultLibrary"]), None);
        assert_eq!(first("variable", &["declaration", "readonly", "local"]), Some("DEFAULT_LOCAL_VARIABLE"));
        assert_eq!(first("function", &["defaultLibrary"]), Some("DEFAULT_FUNCTION_CALL"));
        assert_eq!(first("variable", &["declaration", "readonly", "functionScope"]), Some("DEFAULT_LOCAL_VARIABLE"));
        assert_eq!(first("variable", &["defaultLibrary", "globalScope"]), Some("DEFAULT_GLOBAL_VARIABLE"));
        assert_eq!(first("class", &["deduced", "defaultLibrary", "globalScope"]), None);
        assert_eq!(first("comment", &[]), Some("DEFAULT_LINE_COMMENT"));
    }
}
