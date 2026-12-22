// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/documentation/LspDocumentationData.kt
// - platform/lsp-impl/tests/testSrc/unit/LspDocumentationDataTest.kt

//! A server's hover text, taken apart for the documentation popup.

use lsp_types::{HoverContents, LanguageString, MarkedString, MarkupContent, MarkupKind};

/// `LspDocumentationData`: the definition, code shown above the description.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Documentation {
    /// Where the symbol is defined, such as `alloc::vec`.
    pub path: Option<String>,
    pub definition: Option<String>,
    /// The definition's language, as the server names it.
    pub language: Option<String>,
    pub description: String,
    /// Whether the description is Markdown rather than plain text.
    pub markdown: bool,
}

impl Documentation {
    pub fn new(contents: HoverContents) -> Self {
        let MarkupContent { kind, value } = markup_content(contents);
        if kind != MarkupKind::Markdown {
            return Self { description: value, ..Self::default() };
        }
        let contents = value.replace("\r\n", "\n").replace('\r', "\n");
        match leading_code_fence(&contents) {
            Some((language, code, rest)) => {
                Self { path: None, definition: Some(code), language, description: rest.to_string(), markdown: true }
            }
            None => Self { description: contents, markdown: true, ..Self::default() },
        }
    }

    /// Not in IntelliJ: for a server whose documentation starts with the symbol's path, if it has one,
    /// and its signature, as code blocks of their own. rust-analyzer's does, after an empty line, which
    /// IntelliJ takes for a description with two code blocks.
    pub fn split_path(&mut self) {
        if !self.markdown || self.definition.is_some() {
            return;
        }
        let Some((language, first, rest)) = leading_code_fence(self.description.trim_start_matches('\n')) else { return };
        let (path, (language, definition, rest)) = match leading_code_fence(rest.trim_start_matches('\n')) {
            Some(second) => (Some(first), second),
            None => (None, (language, first, rest)),
        };
        *self = Self { path, definition: Some(definition), language, description: rest.to_string(), markdown: true };
    }

    pub fn is_empty(&self) -> bool {
        self.definition.as_deref().unwrap_or_default().trim().is_empty() && self.description.trim().is_empty()
    }
}

/// The older forms of a hover's contents as Markdown.
fn markup_content(contents: HoverContents) -> MarkupContent {
    let markdown = |string| match string {
        MarkedString::String(text) => text,
        MarkedString::LanguageString(LanguageString { language, value }) => format!("```{language}\n{value}\n```"),
    };
    let value = match contents {
        HoverContents::Markup(content) => return content,
        HoverContents::Scalar(string) => markdown(string),
        HoverContents::Array(strings) => strings.into_iter().map(markdown).collect::<Vec<_>>().join("\n\n"),
    };
    MarkupContent { kind: MarkupKind::Markdown, value }
}

/// `parseLeadingCodeFence`: the language and the code of a closed fence that opens the text, and the
/// text after it. The fence is at the very start: rust-analyzer's answers, which begin with an empty
/// line, are all description.
fn leading_code_fence(contents: &str) -> Option<(Option<String>, String, &str)> {
    let ticks = contents.bytes().take_while(|byte| *byte == b'`').count();
    if ticks < 3 {
        return None;
    }
    let info_end = contents.find('\n')?;
    let mut start = info_end + 1;
    for line in contents[start..].split_inclusive('\n') {
        let text = line.strip_suffix('\n').unwrap_or(line);
        let fence = text.trim_end_matches([' ', '\t']);
        if fence.len() >= ticks && fence.bytes().all(|byte| byte == b'`') {
            let language = contents[ticks..info_end].trim().split(' ').next().filter(|name| !name.is_empty());
            let code = trim_indent(&contents[info_end + 1..start]).trim_end().to_string();
            return Some((language.map(str::to_string), code, &contents[start + text.len()..]));
        }
        start += line.len();
    }
    None
}

/// Kotlin's `trimIndent`.
fn trim_indent(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let indent = |line: &&str| line.len() - line.trim_start().len();
    let common = lines.iter().filter(|line| !line.trim().is_empty()).map(indent).min().unwrap_or(0);
    let blank = |index: usize| (index == 0 || index + 1 == lines.len()) && lines[index].trim().is_empty();
    let kept = lines.iter().enumerate().filter(|(index, _)| !blank(*index));
    kept.map(|(_, line)| line.get(common..).unwrap_or_default()).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn markdown(text: &str) -> Documentation {
        Documentation::new(HoverContents::Markup(MarkupContent { kind: MarkupKind::Markdown, value: text.into() }))
    }

    fn parts(data: &Documentation) -> (Option<&str>, Option<&str>, &str) {
        (data.definition.as_deref(), data.language.as_deref(), &data.description)
    }

    #[test]
    fn a_fence_splits_into_definition_and_description() {
        let data = markdown("```kotlin\nfun foo()\n```\nDoc");
        assert_eq!(parts(&data), (Some("fun foo()"), Some("kotlin"), "\nDoc"));
        assert!(data.markdown);
    }

    #[test]
    fn a_longer_fence_leaves_no_backtick_in_the_description() {
        let data = markdown("````kotlin\nprivate fun bundledEulaFile(): Path\n````\n");
        assert_eq!(parts(&data), (Some("private fun bundledEulaFile(): Path"), Some("kotlin"), "\n"));
    }

    #[test]
    fn backticks_inside_the_code_stay_in_the_definition() {
        assert_eq!(parts(&markdown("````kotlin\nval s = ```\n````\nDoc")), (Some("val s = ```"), Some("kotlin"), "\nDoc"));
    }

    #[test]
    fn the_closing_fence_may_be_longer() {
        assert_eq!(parts(&markdown("```\ncode\n`````\nDoc")), (Some("code"), None, "\nDoc"));
    }

    #[test]
    fn text_without_a_closed_leading_fence_is_a_description() {
        for text in ["Plain **doc**\n```\ncode\n```", "```kotlin\nfun foo()"] {
            assert_eq!(parts(&markdown(text)), (None, None, text));
        }
    }

    #[test]
    fn plain_text_is_kept() {
        let contents = MarkupContent { kind: MarkupKind::PlainText, value: "```not a fence```".into() };
        let data = Documentation::new(HoverContents::Markup(contents));
        assert_eq!(parts(&data), (None, None, "```not a fence```"));
        assert!(!data.markdown);
    }

    #[test]
    fn a_fence_after_an_empty_line_is_no_definition() {
        let text = "\n```rust\nraprobe\n```\n\n```rust\nfn add(a: u32) -> u32\n```\n\n---\n\nAdds.";
        assert_eq!(parts(&markdown(text)), (None, None, text));
    }

    #[test]
    fn a_path_and_a_signature_are_split() {
        let split = |text| {
            let mut data = markdown(text);
            data.split_path();
            (data.path.clone().unwrap_or_default(), data.definition.clone().unwrap_or_default(), data.description.clone())
        };
        let parts = |path: &str, definition: &str, description: &str| (path.into(), definition.into(), description.into());
        let method = "\n```rust\na::B\n```\n\n```rust\nimpl B\nfn c()\n```\n\n---\n\nDoc.\n\n```rust\nc()\n```";
        assert_eq!(split(method), parts("a::B", "impl B\nfn c()", "\n\n---\n\nDoc.\n\n```rust\nc()\n```"));
        assert_eq!(split("\n```rust\nlet a: u8\n```\n\n---\n\nsize = 1"), parts("", "let a: u8", "\n\n---\n\nsize = 1"));
        assert_eq!(split("```rust\n&str\n```\n---\n\nvalue"), parts("", "&str", "\n---\n\nvalue"));
        assert_eq!(split("Text\n\n```rust\na\n```"), parts("", "", "Text\n\n```rust\na\n```"));
    }

    #[test]
    fn the_older_forms_become_markdown() {
        let code = MarkedString::LanguageString(LanguageString { language: "go".into(), value: "func f()".into() });
        let data = Documentation::new(HoverContents::Array(vec![code, MarkedString::String("Doc".into())]));
        assert_eq!(parts(&data), (Some("func f()"), Some("go"), "\n\nDoc"));
    }
}
