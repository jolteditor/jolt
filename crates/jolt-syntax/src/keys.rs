// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/core-api/src/com/intellij/openapi/editor/DefaultLanguageHighlighterColors.java (the keys and their fallbacks)
// - platform/usageView/src/com/intellij/usages/ChunkExtractor.java (isHighlightedAsComment, isHighlightedAsString)
// - java/java-frontback-psi-impl/src/com/intellij/ide/highlighter/JavaHighlightingColors.java
// - json/src/com/intellij/json/highlighting/JsonSyntaxHighlighterFactory.java
// - plugins/yaml/src/YAMLHighlighter.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/highlighting/MarkdownHighlighterColors.java
// - python/python-syntax-core/src/com/jetbrains/python/highlighting/PyHighlighter.java
// - plugins/sh/core/src/com/intellij/sh/highlighter/ShHighlighterColors.java
// - xml/xml-psi-impl/src/com/intellij/openapi/editor/XmlHighlighterColors.java

//! The color scheme keys of the grammars' captures. Which capture takes which key is Jolt's
//! choice; the keys, and what each falls back to, are IntelliJ's.

/// A capture's keys: the first one the scheme defines gives the attributes, and the text's own
/// apply when it defines none (`TextAttributesKey.getFallbackAttributeKey`).
pub type Keys = &'static [&'static str];
type Captures = &'static [(&'static str, Keys)];

const IDENTIFIER: &str = "DEFAULT_IDENTIFIER";
const HTML_ENTITY: Keys = &["HTML_ENTITY_REFERENCE", "DEFAULT_ENTITY", "DEFAULT_VALID_STRING_ESCAPE"];

/// A capture takes the longest entry that is it or its dotted prefix, one of its language's before one of these.
const CAPTURES: Captures = &[
    ("attribute", &["DEFAULT_METADATA"]),
    ("boolean", &["DEFAULT_KEYWORD"]),
    ("comment", &["DEFAULT_LINE_COMMENT"]),
    ("comment.block", &["DEFAULT_BLOCK_COMMENT"]),
    ("comment.documentation", &["DEFAULT_DOC_COMMENT"]),
    ("constant", &["DEFAULT_CONSTANT", IDENTIFIER]),
    ("constant.builtin", &["DEFAULT_KEYWORD"]),
    ("constant.numeric", &["DEFAULT_NUMBER"]),
    ("constructor", &["DEFAULT_CLASS_REFERENCE", IDENTIFIER]),
    ("css.selector", &["DEFAULT_KEYWORD"]),
    ("delimiter", &["DEFAULT_SEMICOLON"]),
    ("escape", &["DEFAULT_VALID_STRING_ESCAPE"]),
    ("escape.invalid", &["DEFAULT_INVALID_STRING_ESCAPE"]),
    ("function", &["DEFAULT_FUNCTION_CALL", IDENTIFIER]),
    ("function.definition", &["DEFAULT_FUNCTION_DECLARATION", IDENTIFIER]),
    ("function.macro", &["DEFAULT_FUNCTION_DECLARATION", IDENTIFIER]),
    ("function.special", &["DEFAULT_FUNCTION_DECLARATION", IDENTIFIER]),
    ("keyword", &["DEFAULT_KEYWORD"]),
    // Not `DEFAULT_LABEL`: the old default scheme makes it bold and underlined.
    ("label", &[IDENTIFIER]),
    ("number", &["DEFAULT_NUMBER"]),
    ("operator", &["DEFAULT_OPERATION_SIGN"]),
    ("plain", &[]),
    ("property", &["DEFAULT_INSTANCE_FIELD", IDENTIFIER]),
    ("punctuation.brace", &["DEFAULT_BRACES"]),
    ("punctuation.bracket", &["DEFAULT_BRACKETS"]),
    ("punctuation.comma", &["DEFAULT_COMMA"]),
    ("punctuation.delimiter", &["DEFAULT_DOT"]),
    ("punctuation.dot", &["DEFAULT_DOT"]),
    ("punctuation.parenthesis", &["DEFAULT_PARENTHS"]),
    ("punctuation.semicolon", &["DEFAULT_SEMICOLON"]),
    ("string", &["DEFAULT_STRING"]),
    ("string.escape", &["DEFAULT_VALID_STRING_ESCAPE"]),
    ("tag", &["HTML_TAG_NAME", "DEFAULT_KEYWORD"]),
    ("tag.attribute", &["HTML_ATTRIBUTE_NAME", "DEFAULT_ATTRIBUTE", IDENTIFIER]),
    ("tag.bracket", &["HTML_TAG", "DEFAULT_TAG"]),
    ("tag.code", &[]),
    ("tag.whole", &["HTML_TAG", "DEFAULT_TAG"]),
    ("type", &["DEFAULT_CLASS_REFERENCE", IDENTIFIER]),
    ("type.builtin", &["DEFAULT_KEYWORD"]),
    ("type.definition", &["DEFAULT_CLASS_NAME", IDENTIFIER]),
    ("type.interface", &["DEFAULT_INTERFACE_NAME", IDENTIFIER]),
    ("type.keyword", &["DEFAULT_KEYWORD"]),
    ("variable", &["DEFAULT_LOCAL_VARIABLE", IDENTIFIER]),
    ("variable.builtin", &["DEFAULT_KEYWORD"]),
    ("variable.parameter", &["DEFAULT_PARAMETER", IDENTIFIER]),
];

const HTML: Captures = &[
    ("comment", &["HTML_COMMENT", "DEFAULT_LINE_COMMENT"]),
    ("entity", HTML_ENTITY),
    ("plain", &["HTML_CODE"]),
    ("string", &["HTML_ATTRIBUTE_VALUE", "DEFAULT_STRING"]),
    ("tag.custom", &["HTML_CUSTOM_TAG_NAME", "HTML_TAG_NAME", "DEFAULT_KEYWORD"]),
];

const JSON: Captures = &[
    ("comment", &["JSON.LINE_COMMENT", "DEFAULT_LINE_COMMENT"]),
    ("comment.block", &["JSON.BLOCK_COMMENT", "DEFAULT_BLOCK_COMMENT"]),
    ("escape", &["JSON.VALID_ESCAPE", "DEFAULT_VALID_STRING_ESCAPE"]),
    ("escape.invalid", &["JSON.INVALID_ESCAPE", "DEFAULT_INVALID_STRING_ESCAPE"]),
    ("identifier", &["JSON.IDENTIFIER", IDENTIFIER]),
    ("keyword", &["JSON.KEYWORD", "DEFAULT_KEYWORD"]),
    ("number", &["JSON.NUMBER", "DEFAULT_NUMBER"]),
    ("property", &["JSON.PROPERTY_KEY", "DEFAULT_INSTANCE_FIELD", IDENTIFIER]),
    ("punctuation.brace", &["JSON.BRACES", "DEFAULT_BRACES"]),
    ("punctuation.bracket", &["JSON.BRACKETS", "DEFAULT_BRACKETS"]),
    ("punctuation.colon", &["JSON.COLON", "DEFAULT_SEMICOLON"]),
    ("punctuation.comma", &["JSON.COMMA", "DEFAULT_COMMA"]),
    ("string", &["JSON.STRING", "DEFAULT_STRING"]),
];

/// Those named `…marker` and the like show in their own attributes only, the others over those they are in: see [`is_layered`].
const MARKDOWN: Captures = &[
    ("alert.caution", &["MARKDOWN_ALERT_TITLE_CAUTION", "CONSOLE_RED_OUTPUT"]),
    ("alert.important", &["MARKDOWN_ALERT_TITLE_IMPORTANT", "CONSOLE_MAGENTA_OUTPUT"]),
    ("alert.note", &["MARKDOWN_ALERT_TITLE_NOTE", "CONSOLE_BLUE_OUTPUT"]),
    ("alert.tip", &["MARKDOWN_ALERT_TITLE_TIP", "CONSOLE_GREEN_OUTPUT"]),
    ("alert.warning", &["MARKDOWN_ALERT_TITLE_WARNING", "CONSOLE_YELLOW_OUTPUT"]),
    ("bold", &["MARKDOWN_BOLD"]),
    ("bold.marker", &["MARKDOWN_BOLD_MARKER", "DEFAULT_KEYWORD"]),
    ("citation", &["MARKDOWN_CITATION", "DEFAULT_CONSTANT", IDENTIFIER]),
    ("code", &["MARKDOWN_CODE_SPAN", "DEFAULT_STRING"]),
    ("code.block", &["MARKDOWN_CODE_BLOCK", "DEFAULT_STRING"]),
    ("code.fence", &["MARKDOWN_CODE_FENCE", "DEFAULT_STRING"]),
    // Code whose language is named has the colors of that one only.
    ("code.fence.injected", &[]),
    ("code.fence.language", &["MARKDOWN_CODE_FENCE_LANGUAGE", "DEFAULT_CONSTANT", IDENTIFIER]),
    ("code.fence.marker", &["MARKDOWN_CODE_FENCE_MARKER", "DEFAULT_KEYWORD"]),
    ("code.marker", &["MARKDOWN_CODE_SPAN_MARKER", "DEFAULT_KEYWORD"]),
    ("footnote", &["MARKDOWN_FOOTNOTE_DEFINITION", "MARKDOWN_CODE_BLOCK", "DEFAULT_STRING"]),
    ("footnote.inline", &["MARKDOWN_INLINE_FOOTNOTE", "DEFAULT_STRING"]),
    ("heading.1", &["MARKDOWN_HEADER_LEVEL_1", "DEFAULT_CONSTANT", IDENTIFIER]),
    ("heading.2", &["MARKDOWN_HEADER_LEVEL_2", "DEFAULT_CONSTANT", IDENTIFIER]),
    ("heading.3", &["MARKDOWN_HEADER_LEVEL_3", "DEFAULT_CONSTANT", IDENTIFIER]),
    ("heading.4", &["MARKDOWN_HEADER_LEVEL_4", "DEFAULT_CONSTANT", IDENTIFIER]),
    ("heading.5", &["MARKDOWN_HEADER_LEVEL_5", "DEFAULT_CONSTANT", IDENTIFIER]),
    ("heading.6", &["MARKDOWN_HEADER_LEVEL_6", "DEFAULT_CONSTANT", IDENTIFIER]),
    ("heading.marker", &["MARKDOWN_HEADER_MARKER", "DEFAULT_KEYWORD"]),
    ("image", &["MARKDOWN_IMAGE", "INJECTED_LANGUAGE_FRAGMENT"]),
    ("link", &["MARKDOWN_EXPLICIT_LINK", "DEFAULT_STRING"]),
    ("link.auto", &["MARKDOWN_AUTO_LINK", "HYPERLINK_ATTRIBUTES"]),
    ("link.definition", &["MARKDOWN_LINK_DEFINITION"]),
    ("link.destination", &["MARKDOWN_LINK_DESTINATION", "DEFAULT_STATIC_METHOD", "DEFAULT_FUNCTION_DECLARATION", IDENTIFIER]),
    ("link.label", &["MARKDOWN_LINK_LABEL", "DEFAULT_KEYWORD"]),
    ("link.reference", &["MARKDOWN_REFERENCE_LINK"]),
    ("link.text", &["MARKDOWN_LINK_TEXT", "HYPERLINK_ATTRIBUTES"]),
    ("link.title", &["MARKDOWN_LINK_TITLE", "DEFAULT_STRING"]),
    ("list.item", &["MARKDOWN_LIST_ITEM"]),
    ("list.marker", &["MARKDOWN_LIST_MARKER", "DEFAULT_KEYWORD"]),
    ("list.ordered", &["MARKDOWN_ORDERED_LIST"]),
    ("list.unordered", &["MARKDOWN_UNORDERED_LIST"]),
    ("italic", &["MARKDOWN_ITALIC"]),
    ("italic.marker", &["MARKDOWN_ITALIC_MARKER", "DEFAULT_KEYWORD"]),
    ("plain", &["MARKDOWN_TEXT"]),
    ("quote", &["MARKDOWN_BLOCK_QUOTE", "DEFAULT_STRING"]),
    ("quote.marker", &["MARKDOWN_BLOCK_QUOTE_MARKER", "DEFAULT_KEYWORD"]),
    ("rule.marker", &["MARKDOWN_HRULE", "DEFAULT_KEYWORD"]),
    ("strikethrough", &["MARKDOWN_STRIKE_THROUGH", "DEPRECATED_ATTRIBUTES"]),
    ("table.marker", &["MARKDOWN_TABLE_SEPARATOR", "DEFAULT_KEYWORD"]),
];

const PYTHON: Captures = &[
    ("attribute", &["PY.DECORATOR", "DEFAULT_METADATA"]),
    ("builtin", &["PY.BUILTIN_NAME", "DEFAULT_PREDEFINED_SYMBOL", IDENTIFIER]),
    ("comment", &["PY.LINE_COMMENT", "DEFAULT_LINE_COMMENT"]),
    ("comment.documentation", &["PY.DOC_COMMENT", "DEFAULT_DOC_COMMENT"]),
    ("constant.builtin", &["PY.KEYWORD", "DEFAULT_KEYWORD"]),
    ("escape", &["PY.VALID_STRING_ESCAPE", "DEFAULT_VALID_STRING_ESCAPE"]),
    ("escape.invalid", &["PY.INVALID_STRING_ESCAPE", "DEFAULT_INVALID_STRING_ESCAPE"]),
    ("function", &["PY.FUNCTION_CALL", "DEFAULT_FUNCTION_CALL", IDENTIFIER]),
    ("function.definition", &["PY.FUNC_DEFINITION", "DEFAULT_FUNCTION_DECLARATION", IDENTIFIER]),
    ("function.definition.nested", &["PY.NESTED_FUNC_DEFINITION", "PY.FUNC_DEFINITION", "DEFAULT_FUNCTION_DECLARATION", IDENTIFIER]),
    ("function.method", &["PY.METHOD_CALL", "PY.FUNCTION_CALL", "DEFAULT_FUNCTION_CALL", IDENTIFIER]),
    ("interpolation.brace", &["PY.FSTRING_FRAGMENT_BRACES", "DEFAULT_VALID_STRING_ESCAPE"]),
    ("interpolation.colon", &["PY.FSTRING_FRAGMENT_COLON", "DEFAULT_VALID_STRING_ESCAPE"]),
    ("interpolation.conversion", &["PY.FSTRING_FRAGMENT_TYPE_CONVERSION", "DEFAULT_VALID_STRING_ESCAPE"]),
    ("keyword", &["PY.KEYWORD", "DEFAULT_KEYWORD"]),
    ("keyword_argument", &["PY.KEYWORD_ARGUMENT", "DEFAULT_PARAMETER", IDENTIFIER]),
    ("number", &["PY.NUMBER", "DEFAULT_NUMBER"]),
    ("operator", &["PY.OPERATION_SIGN", "DEFAULT_OPERATION_SIGN"]),
    ("predefined", &["PY.PREDEFINED_USAGE", "DEFAULT_PREDEFINED_SYMBOL", IDENTIFIER]),
    ("predefined.definition", &["PY.PREDEFINED_DEFINITION", "DEFAULT_PREDEFINED_SYMBOL", IDENTIFIER]),
    ("punctuation.brace", &["PY.BRACES", "DEFAULT_BRACES"]),
    ("punctuation.bracket", &["PY.BRACKETS", "DEFAULT_BRACKETS"]),
    ("punctuation.comma", &["PY.COMMA", "DEFAULT_COMMA"]),
    ("punctuation.dot", &["PY.DOT", "DEFAULT_DOT"]),
    ("punctuation.parenthesis", &["PY.PARENTHS", "DEFAULT_PARENTHS"]),
    ("self", &["PY.SELF_PARAMETER", "DEFAULT_PARAMETER", IDENTIFIER]),
    ("string", &["PY.STRING.U", "DEFAULT_STRING"]),
    ("string.bytes", &["PY.STRING.B", "DEFAULT_STRING"]),
    ("type", &["PY.ANNOTATION", "DEFAULT_CLASS_REFERENCE", IDENTIFIER]),
    ("type.definition", &["PY.CLASS_DEFINITION", "DEFAULT_CLASS_NAME", IDENTIFIER]),
    ("type.parameter", &["PY.TYPE_PARAMETER", "DEFAULT_PARAMETER", IDENTIFIER]),
    ("variable", &["PY.LOCAL_VARIABLE", "DEFAULT_LOCAL_VARIABLE", IDENTIFIER]),
    ("variable.parameter", &["PY.PARAMETER", "DEFAULT_PARAMETER", IDENTIFIER]),
];

const COMMAND: Keys = &["BASH.EXTERNAL_COMMAND", IDENTIFIER];

const SHELL: Captures = &[
    ("backquote", &["BASH.BACKQUOTE", "BASH.EXTERNAL_COMMAND", IDENTIFIER]),
    ("command", COMMAND),
    ("comment", &["BASH.LINE_COMMENT", "DEFAULT_LINE_COMMENT"]),
    ("comment.shebang", &["BASH.SHEBANG", "BASH.LINE_COMMENT", "DEFAULT_LINE_COMMENT"]),
    ("function.definition", &["BASH.FUNCTION_DEF_NAME", "DEFAULT_FUNCTION_DECLARATION", IDENTIFIER]),
    ("heredoc", &["BASH.HERE_DOC", "DEFAULT_TEMPLATE_LANGUAGE_COLOR"]),
    ("heredoc.end", &["BASH.HERE_DOC_END", "DEFAULT_KEYWORD"]),
    ("heredoc.start", &["BASH.HERE_DOC_START", "DEFAULT_KEYWORD"]),
    ("keyword", SHELL_KEYWORD),
    ("number", SHELL_NUMBER),
    ("operator.conditional", &["BASH.CONDITIONAL", "DEFAULT_KEYWORD"]),
    ("operator.redirection", &["BASH.REDIRECTION", "DEFAULT_OPERATION_SIGN"]),
    ("punctuation.brace", &["BASH.BRACE", "DEFAULT_BRACES"]),
    ("punctuation.bracket", &["BASH.BRACKET", "DEFAULT_BRACKETS"]),
    ("punctuation.parenthesis", &["BASH.PAREN", "DEFAULT_PARENTHS"]),
    ("punctuation.semicolon", &[]),
    ("string", &["BASH.STRING", "DEFAULT_STRING"]),
    ("string.raw", &["BASH.RAW_STRING", "DEFAULT_STRING"]),
    ("subshell", &["BASH.SUBSHELL_COMMAND", "BASH.EXTERNAL_COMMAND", IDENTIFIER]),
    ("variable", &["BASH.VAR_USE", "DEFAULT_GLOBAL_VARIABLE", IDENTIFIER]),
    ("variable.composed", &["BASH.VAR_USE_COMPOSED", "BASH.VAR_USE", "DEFAULT_GLOBAL_VARIABLE", IDENTIFIER]),
    ("variable.definition", &["BASH.VAR_DEF", "BASH.VAR_USE", "DEFAULT_GLOBAL_VARIABLE", IDENTIFIER]),
];

/// Those of `$` before a brace or parenthesis too (`ShTokenTypes.DOLLAR`).
pub(crate) const SHELL_KEYWORD: Keys = &["BASH.KEYWORD", "DEFAULT_KEYWORD"];
pub(crate) const SHELL_NUMBER: Keys = &["BASH.NUMBER", "DEFAULT_NUMBER"];

/// The keys are named as those of IntelliJ's TOML plugin, for the schemes that have them. There, booleans and dates look like
/// other text, and quoted keys like strings.
const TOML: Captures = &[
    ("boolean", &["org.toml.BOOLEAN", "DEFAULT_KEYWORD"]),
    ("comment", &["org.toml.COMMENT", "DEFAULT_LINE_COMMENT"]),
    ("date", &["org.toml.DATE", "DEFAULT_NUMBER"]),
    ("escape", &["org.toml.VALID_STRING_ESCAPE", "DEFAULT_VALID_STRING_ESCAPE"]),
    ("escape.invalid", &["org.toml.INVALID_STRING_ESCAPE", "DEFAULT_INVALID_STRING_ESCAPE"]),
    ("key", &["org.toml.KEY", "DEFAULT_KEYWORD"]),
    ("number", &["org.toml.NUMBER", "DEFAULT_NUMBER"]),
    ("string", &["org.toml.STRING", "DEFAULT_STRING"]),
];

const XML: Captures = &[
    ("comment", &["XML_COMMENT", "DEFAULT_LINE_COMMENT"]),
    ("entity", &["XML_ENTITY_REFERENCE", "DEFAULT_ENTITY", "DEFAULT_VALID_STRING_ESCAPE"]),
    ("plain", &["XML_TAG_DATA"]),
    ("prologue", &["XML_PROLOGUE"]),
    ("string", &["XML_ATTRIBUTE_VALUE", "DEFAULT_STRING"]),
    ("tag", &["XML_TAG_NAME", "DEFAULT_KEYWORD"]),
    ("tag.attribute", &["XML_ATTRIBUTE_NAME", "DEFAULT_ATTRIBUTE", IDENTIFIER]),
    ("tag.bracket", &["XML_TAG", "DEFAULT_TAG"]),
    ("tag.whole", &["XML_TAG", "DEFAULT_TAG"]),
];

/// Numbers and words such as `true` have none in IntelliJ, where they are as other text.
const YAML: Captures = &[
    ("comment", &["YAML_COMMENT", "DEFAULT_DOC_COMMENT"]),
    ("key", &["YAML_SCALAR_KEY", "DEFAULT_KEYWORD"]),
    ("label", &["YAML_ANCHOR", IDENTIFIER]),
    ("plain", &["YAML_TEXT"]),
    ("punctuation", &["YAML_SIGN", "DEFAULT_OPERATION_SIGN"]),
    ("string", &["YAML_SCALAR_STRING", "DEFAULT_STRING"]),
    ("string.double", &["YAML_SCALAR_DSTRING", "DEFAULT_STRING"]),
    ("string.folded", &["YAML_SCALAR_VALUE"]),
    ("string.literal", &["YAML_SCALAR_LIST"]),
    ("type", &["YAML_ANCHOR", IDENTIFIER]),
];

/// The captures of the languages that have keys of their own.
fn own_captures(language: &str) -> Captures {
    match language {
        "bash" => SHELL,
        "html" => HTML,
        "json" => JSON,
        "markdown" | "markdown_inline" => MARKDOWN,
        "python" => PYTHON,
        "toml" => TOML,
        "xml" => XML,
        "yaml" => YAML,
        _ => &[],
    }
}

/// Whether a capture's attributes go over those of what it is in, instead of in their place, as those of Markdown do
/// apart from its signs' (`MarkdownHighlightingAnnotator.collectLeafKeys`).
pub(crate) fn is_layered(language: &str, capture: &str) -> bool {
    let is_own = capture.ends_with(".marker")
        || capture.starts_with("alert.")
        || matches!(capture, "code.block" | "code.fence.injected" | "link.auto");
    matches!(language, "markdown" | "markdown_inline") && !is_own
}

/// Whether a capture's attributes show in what is in it too: a here document's background, and that of a tag, whose tokens all
/// have its key and one of their own (`HtmlFileHighlighter`, `XmlFileHighlighter`).
pub(crate) fn is_ground(language: &str, capture: &str) -> bool {
    capture == "tag.whole" || (language, capture) == ("bash", "heredoc")
}

/// Whether a capture's attributes show alone: code in a tag, and entities, which aren't on the tag's background.
pub(crate) fn is_bare(capture: &str) -> bool {
    matches!(capture, "tag.code" | "entity")
}

/// What `keys`, which a server gave for a name, are in a language with keys of its own.
pub fn of_language(language: &str, keys: Keys) -> Keys {
    let Some(general) = keys.first().filter(|_| language == "python") else { return keys };
    let capture = match *general {
        "DEFAULT_CLASS_NAME" => "type.definition",
        "DEFAULT_FUNCTION_CALL" => "function",
        "DEFAULT_FUNCTION_DECLARATION" => "function.definition",
        "DEFAULT_LOCAL_VARIABLE" => "variable",
        "DEFAULT_METADATA" => "attribute",
        "DEFAULT_PARAMETER" => "variable.parameter",
        "TYPE_PARAMETER_NAME_ATTRIBUTES" => "type.parameter",
        _ => return keys,
    };
    self::keys(language, capture).unwrap_or(keys)
}

/// Whether `keys` are a comment's (`ChunkExtractor.isHighlightedAsComment`, which follows the
/// fallbacks too).
pub fn is_comment(keys: Keys) -> bool {
    keys.iter().any(|key| matches!(*key, "DEFAULT_DOC_COMMENT" | "DEFAULT_LINE_COMMENT" | "DEFAULT_BLOCK_COMMENT"))
}

/// Whether the syntax tells more about a name than a language server that says it is a `name`: that it is a
/// field where the server says variable, or that it is one of Python's own, which its servers don't tell.
pub fn is_more_telling(syntax: Keys, name: Keys) -> bool {
    let general = |keys: Keys| keys.iter().find(|key| key.starts_with("DEFAULT_")).copied().unwrap_or_default();
    match syntax.first().copied().unwrap_or_default() {
        // One's own thing may have such a name.
        "PY.BUILTIN_NAME" => matches!(general(name), "DEFAULT_CLASS_REFERENCE" | "DEFAULT_FUNCTION_CALL"),
        "PY.KEYWORD_ARGUMENT" | "PY.PREDEFINED_DEFINITION" | "PY.PREDEFINED_USAGE" | "PY.SELF_PARAMETER" => true,
        "PY.NESTED_FUNC_DEFINITION" => general(name) == "DEFAULT_FUNCTION_DECLARATION",
        "PY.METHOD_CALL" => general(name) == "DEFAULT_FUNCTION_CALL",
        "PY.ANNOTATION" => general(name) == "DEFAULT_CLASS_REFERENCE",
        _ => match general(syntax) {
            "DEFAULT_INSTANCE_FIELD" => general(name) == "DEFAULT_LOCAL_VARIABLE",
            // A property's function.
            "DEFAULT_FUNCTION_DECLARATION" => general(name) == "DEFAULT_INSTANCE_FIELD",
            _ => false,
        },
    }
}

/// Whether `keys` are a string's or an escape's in one (`ChunkExtractor.isHighlightedAsString`).
pub fn is_string(keys: Keys) -> bool {
    keys.iter().any(|key| matches!(*key, "DEFAULT_STRING" | "DEFAULT_VALID_STRING_ESCAPE" | "DEFAULT_INVALID_STRING_ESCAPE"))
}

/// The keys of a capture, or none for one that sets no attributes (`@embedded`).
pub(crate) fn keys(language: &str, capture: &str) -> Option<Keys> {
    let find = |captures: Captures| {
        let mut names = std::iter::successors(Some(capture), |name| Some(name.rsplit_once('.')?.0));
        names.find_map(|name| captures.iter().find(|(known, _)| *known == name)).map(|(_, keys)| *keys)
    };
    find(own_captures(language)).or_else(|| find(CAPTURES))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_prefix() {
        assert_eq!(keys("rust", "function.method.builtin"), keys("rust", "function"));
        assert_eq!(keys("rust", "comment.documentation"), Some(&["DEFAULT_DOC_COMMENT"][..]));
        assert_eq!(keys("rust", "embedded"), None);
        assert_eq!(keys("yaml", "punctuation.delimiter"), Some(&["YAML_SIGN", "DEFAULT_OPERATION_SIGN"][..]));
        assert_eq!(keys("yaml", "number"), Some(&["DEFAULT_NUMBER"][..]));
    }

    #[test]
    fn names_of_a_server() {
        let name = |keys: Keys| of_language("python", keys)[0];
        assert_eq!(name(&["DEFAULT_PARAMETER", IDENTIFIER]), "PY.PARAMETER");
        assert_eq!(name(&["DEFAULT_CONSTANT", IDENTIFIER]), "DEFAULT_CONSTANT");
        assert_eq!(of_language("rust", &["DEFAULT_PARAMETER"]), ["DEFAULT_PARAMETER"]);
        let field = keys("python", "property").unwrap();
        assert!(is_more_telling(field, of_language("python", &["DEFAULT_LOCAL_VARIABLE", IDENTIFIER])));
        assert!(!is_more_telling(keys("python", "function").unwrap(), &["DEFAULT_CLASS_REFERENCE", IDENTIFIER]));
    }
}
