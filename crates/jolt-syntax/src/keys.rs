// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/core-api/src/com/intellij/openapi/editor/DefaultLanguageHighlighterColors.java (the keys and their fallbacks)
// - platform/usageView/src/com/intellij/usages/ChunkExtractor.java (isHighlightedAsComment, isHighlightedAsString)
// - java/java-frontback-psi-impl/src/com/intellij/ide/highlighter/JavaHighlightingColors.java
// - json/src/com/intellij/json/highlighting/JsonSyntaxHighlighterFactory.java
// - plugins/yaml/src/YAMLHighlighter.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/highlighting/MarkdownHighlighterColors.java
// - python/python-syntax-core/src/com/jetbrains/python/highlighting/PyHighlighter.java
// - xml/xml-psi-impl/src/com/intellij/openapi/editor/XmlHighlighterColors.java

//! The color scheme keys of the grammars' captures. Which capture takes which key is Jolt's
//! choice; the keys, and what each falls back to, are IntelliJ's.

/// A capture's keys: the first one the scheme defines gives the attributes, and the text's own
/// apply when it defines none (`TextAttributesKey.getFallbackAttributeKey`).
pub type Keys = &'static [&'static str];

const IDENTIFIER: &str = "DEFAULT_IDENTIFIER";
pub(crate) const HTML_ENTITY: Keys = &["HTML_ENTITY_REFERENCE", "DEFAULT_ENTITY", "DEFAULT_VALID_STRING_ESCAPE"];

/// In lookup order: a capture takes the longest entry that is it or its dotted prefix.
const CAPTURES: &[(&str, Keys)] = &[
    ("attribute", &["DEFAULT_METADATA"]),
    ("boolean", &["DEFAULT_KEYWORD"]),
    ("comment", &["DEFAULT_LINE_COMMENT"]),
    ("comment.documentation", &["DEFAULT_DOC_COMMENT"]),
    ("constant", &["DEFAULT_CONSTANT", IDENTIFIER]),
    ("constant.builtin", &["DEFAULT_KEYWORD"]),
    ("constant.numeric", &["DEFAULT_NUMBER"]),
    ("constructor", &["DEFAULT_CLASS_REFERENCE", IDENTIFIER]),
    ("css.selector", &["DEFAULT_KEYWORD"]),
    ("delimiter", &["DEFAULT_SEMICOLON"]),
    ("escape", &["DEFAULT_VALID_STRING_ESCAPE"]),
    ("function", &["DEFAULT_FUNCTION_CALL", IDENTIFIER]),
    ("function.definition", &["DEFAULT_FUNCTION_DECLARATION", IDENTIFIER]),
    ("function.macro", &["DEFAULT_FUNCTION_DECLARATION", IDENTIFIER]),
    ("function.special", &["DEFAULT_FUNCTION_DECLARATION", IDENTIFIER]),
    ("html.attribute", &["HTML_ATTRIBUTE_NAME", "DEFAULT_ATTRIBUTE", IDENTIFIER]),
    ("html.entity", HTML_ENTITY),
    ("keyword", &["DEFAULT_KEYWORD"]),
    // Not `DEFAULT_LABEL`: the old default scheme makes it bold and underlined.
    ("label", &[IDENTIFIER]),
    ("markdown.bold", &["MARKDOWN_BOLD"]),
    ("markdown.code", &["MARKDOWN_CODE_SPAN", "DEFAULT_STRING"]),
    ("markdown.destination", &["MARKDOWN_LINK_DESTINATION", "DEFAULT_STATIC_METHOD", "DEFAULT_FUNCTION_DECLARATION", IDENTIFIER]),
    ("markdown.fence", &["MARKDOWN_CODE_FENCE", "DEFAULT_STRING"]),
    ("markdown.heading", &["MARKDOWN_HEADER_LEVEL_1"]),
    ("markdown.italic", &["MARKDOWN_ITALIC"]),
    ("markdown.link", &["MARKDOWN_LINK_TEXT", "HYPERLINK_ATTRIBUTES"]),
    ("markdown.list", &["MARKDOWN_LIST_MARKER", "DEFAULT_KEYWORD"]),
    ("markdown.quote", &["MARKDOWN_BLOCK_QUOTE_MARKER", "DEFAULT_KEYWORD"]),
    ("number", &["DEFAULT_NUMBER"]),
    ("operator", &["DEFAULT_OPERATION_SIGN"]),
    ("plain", &[]),
    ("property", &["DEFAULT_INSTANCE_FIELD", IDENTIFIER]),
    ("punctuation.bracket", &["DEFAULT_BRACES"]),
    ("punctuation.delimiter", &["DEFAULT_DOT"]),
    ("python.builtin", &["PY.BUILTIN_NAME", "DEFAULT_PREDEFINED_SYMBOL", IDENTIFIER]),
    ("python.keyword_argument", &["PY.KEYWORD_ARGUMENT", "DEFAULT_PARAMETER", IDENTIFIER]),
    ("python.predefined", &["PY.PREDEFINED_USAGE", "DEFAULT_PREDEFINED_SYMBOL", IDENTIFIER]),
    ("python.self", &["PY.SELF_PARAMETER", "DEFAULT_PARAMETER", IDENTIFIER]),
    ("string", &["DEFAULT_STRING"]),
    ("string.escape", &["DEFAULT_VALID_STRING_ESCAPE"]),
    ("tag", &["HTML_TAG_NAME", "DEFAULT_KEYWORD"]),
    ("tag.bracket", &["HTML_TAG", "DEFAULT_TAG"]),
    ("type", &["DEFAULT_CLASS_REFERENCE", IDENTIFIER]),
    ("type.builtin", &["DEFAULT_KEYWORD"]),
    ("type.keyword", &["DEFAULT_KEYWORD"]),
    ("variable", &["DEFAULT_LOCAL_VARIABLE", IDENTIFIER]),
    ("variable.builtin", &["DEFAULT_KEYWORD"]),
    ("variable.parameter", &["DEFAULT_PARAMETER", IDENTIFIER]),
    ("xml.attribute", &["XML_ATTRIBUTE_NAME", "DEFAULT_ATTRIBUTE", IDENTIFIER]),
    ("xml.entity", &["XML_ENTITY_REFERENCE", "DEFAULT_ENTITY", "DEFAULT_VALID_STRING_ESCAPE"]),
    ("xml.prologue", &["XML_PROLOGUE"]),
    ("xml.tag", &["XML_TAG_NAME", "DEFAULT_KEYWORD"]),
    ("xml.tag.bracket", &["XML_TAG", "DEFAULT_TAG"]),
    ("yaml.key", &["YAML_SCALAR_KEY", "DEFAULT_KEYWORD"]),
];

/// Whether `keys` are a comment's (`ChunkExtractor.isHighlightedAsComment`, which follows the
/// fallbacks too).
pub fn is_comment(keys: Keys) -> bool {
    keys.iter().any(|key| matches!(*key, "DEFAULT_DOC_COMMENT" | "DEFAULT_LINE_COMMENT" | "DEFAULT_BLOCK_COMMENT"))
}

/// Whether the syntax tells more about a name than a language server that says it is a `name`: that it is a
/// field where the server says variable, or that it is one of Python's own, which its servers don't tell.
pub fn is_more_telling(syntax: Keys, name: Keys) -> bool {
    let (Some(syntax), Some(name)) = (syntax.first(), name.first()) else { return false };
    match *syntax {
        "DEFAULT_INSTANCE_FIELD" => *name == "DEFAULT_LOCAL_VARIABLE",
        // A property's function.
        "DEFAULT_FUNCTION_DECLARATION" => *name == "DEFAULT_INSTANCE_FIELD",
        // One's own thing may have such a name.
        "PY.BUILTIN_NAME" => matches!(*name, "DEFAULT_CLASS_REFERENCE" | "DEFAULT_FUNCTION_CALL"),
        syntax => syntax.starts_with("PY."),
    }
}

/// Whether `keys` are a string's or an escape's in one (`ChunkExtractor.isHighlightedAsString`).
pub fn is_string(keys: Keys) -> bool {
    keys.iter().any(|key| matches!(*key, "DEFAULT_STRING" | "DEFAULT_VALID_STRING_ESCAPE" | "DEFAULT_INVALID_STRING_ESCAPE"))
}

/// The keys of a capture, or none for one that sets no attributes (`@embedded`).
pub(crate) fn keys(capture: &str) -> Option<Keys> {
    let mut name = capture;
    loop {
        if let Ok(i) = CAPTURES.binary_search_by_key(&name, |(name, _)| name) {
            return Some(CAPTURES[i].1);
        }
        name = name.rsplit_once('.')?.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_prefix() {
        assert!(CAPTURES.is_sorted_by_key(|(name, _)| name));
        assert_eq!(keys("function.method.builtin"), keys("function"));
        assert_eq!(keys("comment.documentation"), Some(&["DEFAULT_DOC_COMMENT"][..]));
        assert_eq!(keys("embedded"), None);
    }
}
