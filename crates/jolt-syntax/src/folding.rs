// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees:
// - java/java-psi-impl/src/com/intellij/codeInsight/folding/impl/CommentFoldingUtil.java
// - java/java-psi-impl/src/com/intellij/codeInsight/folding/impl/JavaBackendFoldings.java
// - java/java-psi-impl/src/com/intellij/codeInsight/folding/impl/JavaFoldingUtil.java
// - java/java-psi-impl/src/com/intellij/codeInsight/folding/impl/JavaFrontendFoldings.java
// - json/src/com/intellij/json/editor/folding/JsonFoldingBuilder.java
// - platform/lang-impl/src/com/intellij/lang/customFolding/NetBeansCustomFoldingProvider.java
// - platform/lang-impl/src/com/intellij/lang/customFolding/VisualStudioCustomFoldingProvider.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/folding/MarkdownFoldingBuilder.kt
// - plugins/sh/core/src/com/intellij/sh/editor/ShFoldingBuilder.java
// - plugins/toml/frontend/src/org/toml/ide/folding/TomlFoldingBuilder.kt
// - plugins/yaml/src/folding/YAMLFoldingBuilder.java
// - python/python-syntax/src/com/jetbrains/python/PythonFoldingBuilder.kt
// - xml/xml-common/src/com/intellij/lang/XmlCodeFoldingBuilder.java

//! What can be folded in a text, from its syntax tree. Languages that IntelliJ has no open rules for get those of Java,
//! as far as they fit.

use std::collections::HashSet;
use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::elements::{brackets, child, range as trimmed};
use crate::tags::{RAW_ELEMENTS, Tags};
use crate::typing::{Literal, literal};
use crate::{Syntax, for_each_tree, markup};

/// What a part is, as far as an option says whether it is folded at first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldKind {
    FileHeader,
    Imports,
    DocComment,
    Comment,
    Method,
    /// Between two comments that name it.
    Region {
        collapsed: bool,
    },
    FrontMatter,
    Link,
    Table,
    CodeFence,
    Tag,
    StyleAttribute,
    Entity,
    DataUri,
}

/// A part of the text that can be folded. The range is of bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    pub range: Range<usize>,
    pub kind: Option<FoldKind>,
    /// What shows in its place.
    pub placeholder: String,
}

/// `XmlFoldingBuilder.MIN_TEXT_RANGE_LENGTH`.
const MIN_TAG_LENGTH: usize = 3;

const BLOCK: &str = "{...}";
const DOTS: &str = "...";

/// Those with comments as in C, and a licence at their start.
const C_LIKE: [&str; 11] = ["rust", "c", "cpp", "javascript", "typescript", "tsx", "go", "java", "css", "php", "c_sharp"];

struct Finder<'a> {
    language: &'static str,
    text: &'a str,
    /// Where each line starts.
    lines: &'a [usize],
    /// Where the comments start that name a region.
    markers: HashSet<usize>,
    seen: HashSet<(usize, usize)>,
    found: Vec<Fold>,
}

/// `StringUtil.shortenTextWithEllipsis`.
fn shorten(text: &str, length: usize, suffix: usize, dots: &str) -> String {
    let count = text.chars().count();
    if count <= length {
        return text.to_owned();
    }
    let prefix = length.saturating_sub(suffix + dots.chars().count());
    text.chars().take(prefix).chain(dots.chars()).chain(text.chars().skip(count - suffix)).collect()
}

/// `text` after `[/*#-]*\s*` and `word`.
fn after_marker<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    text.trim_start_matches(['/', '*', '#', '-']).trim_start().strip_prefix(word)
}

enum Marker {
    Start { name: String, collapsed: bool },
    End,
}

/// Whether a comment starts or ends a region of its own (`CustomFoldingProvider`).
fn marker(comment: &str) -> Option<Marker> {
    let text = comment.strip_prefix("<!--").map_or(comment, |text| text.strip_suffix("-->").unwrap_or(text));
    if text.contains("</editor-fold") || after_marker(text, "endregion").is_some() {
        return Some(Marker::End);
    }
    let quoted = |attribute: &str| {
        let value = text.split_once(attribute)?.1.trim_start().strip_prefix('=')?.trim_start().strip_prefix('"')?;
        Some(value.split_once('"')?.0.trim())
    };
    let (name, collapsed) = if text.contains("<editor-fold") {
        (quoted("desc").unwrap_or_default(), quoted("defaultstate") == Some("collapsed"))
    } else {
        let name = after_marker(text, "region")?;
        (name.strip_suffix("*/").unwrap_or(name).trim(), false)
    };
    let name = if name.is_empty() { DOTS } else { name };
    Some(Marker::Start { name: name.to_owned(), collapsed })
}

fn is_block_comment(text: &str) -> bool {
    text.starts_with("/*")
}

fn is_import(language: &str, node: Node) -> bool {
    match language {
        "java" => node.kind() == "import_declaration",
        "javascript" | "typescript" | "tsx" => node.kind() == "import_statement",
        "c_sharp" => node.kind() == "using_directive",
        "php" => node.kind() == "namespace_use_declaration",
        "rust" => node.kind() == "use_declaration",
        "c" | "cpp" => node.kind() == "preproc_include",
        "python" => matches!(node.kind(), "import_statement" | "import_from_statement"),
        _ => false,
    }
}

fn plural(count: usize, one: &str) -> String {
    format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

fn named_count(node: Node, kinds: &[&str]) -> usize {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).filter(|child| kinds.contains(&child.kind())).count()
}

impl<'a> Finder<'a> {
    /// Whether an element's text is read as it is, but for its entities (`HtmlDefaultEmbeddedContentSupport`).
    fn is_raw(&self, element: Node) -> bool {
        let name = markup::opening(element).and_then(markup::name).map_or("", |name| self.text(name.byte_range()));
        self.language == "html" && RAW_ELEMENTS.iter().any(|raw| name.eq_ignore_ascii_case(raw))
    }

    fn range(&self, node: Node) -> Range<usize> {
        trimmed(node, &|byte| self.text.as_bytes().get(byte).copied())
    }

    fn text(&self, range: Range<usize>) -> &'a str {
        self.text.get(range).unwrap_or_default()
    }

    fn line(&self, byte: usize) -> usize {
        self.lines.partition_point(|start| *start <= byte).saturating_sub(1)
    }

    fn line_end(&self, line: usize) -> usize {
        self.lines.get(line + 1).map_or(self.text.len(), |next| next - 1)
    }

    fn has_lines(&self, range: &Range<usize>) -> bool {
        range.len() > 1 && self.line(range.start) < self.line(range.end - 1)
    }

    fn add(&mut self, range: Range<usize>, kind: Option<FoldKind>, placeholder: impl Into<String>) {
        if range.end > range.start && range.end <= self.text.len() && self.seen.insert((range.start, range.end)) {
            self.found.push(Fold { range, kind, placeholder: placeholder.into() });
        }
    }

    /// With more than one line.
    fn add_lines(&mut self, range: Range<usize>, kind: Option<FoldKind>, placeholder: impl Into<String>) {
        if self.has_lines(&range) {
            self.add(range, kind, placeholder);
        }
    }

    /// Unless its placeholder is as long (`allowOneLiners`).
    fn add_longer(&mut self, range: Range<usize>, kind: Option<FoldKind>, placeholder: &str) {
        if range.len() > placeholder.len() {
            self.add(range, kind, placeholder);
        }
    }

    fn find(&mut self, root: Node) {
        self.find_regions(root);
        self.find_header(root);
        let mut open = vec![root];
        while let Some(node) = open.pop() {
            let mut cursor = node.walk();
            let children: Vec<_> = node.children(&mut cursor).collect();
            match self.language {
                "json" => self.json(node),
                "yaml" => self.yaml(node, &children),
                "toml" => self.toml(node, &children),
                "bash" => self.bash(node, &children),
                "markdown" => self.markdown(node),
                "markdown_inline" => self.link(node),
                "html" | "xml" => self.tag(node),
                "python" => self.python(node),
                "ruby" => self.ruby(node, &children),
                "java" => self.java(node),
                _ => self.brackets(node),
            }
            if matches!(node.kind(), "jsx_element" | "jsx_self_closing_element") {
                self.tag(node);
            }
            self.comments(&children);
            self.imports(&children);
            open.extend(children.into_iter().rev());
        }
    }

    fn is_comment(&self, node: Node) -> bool {
        literal(node) == Some(Literal::Comment)
    }

    /// `CustomFoldingBuilder.addCustomFoldingRegionsRecursively`.
    fn find_regions(&mut self, root: Node) {
        if self.language == "json" || self.language == "text" {
            return;
        }
        let mut open = vec![root];
        let mut starts = Vec::new();
        while let Some(node) = open.pop() {
            if self.is_comment(node) || node.kind().starts_with("preproc_region") || node.kind().starts_with("preproc_endregion") {
                let range = self.range(node);
                match marker(self.text(range.clone())) {
                    Some(Marker::Start { name, collapsed }) => starts.push((range.start, name, collapsed)),
                    Some(Marker::End) => {
                        if let Some((start, name, collapsed)) = starts.pop() {
                            self.markers.extend([start, range.start]);
                            // Between `<!--` and `-->`.
                            let inset = if self.text(start..range.end).starts_with("<!--") { (4, 3) } else { (0, 0) };
                            self.add(start + inset.0..range.end - inset.1, Some(FoldKind::Region { collapsed }), name);
                        }
                    }
                    None => {}
                }
            } else if node.child_count() > 0 {
                let mut cursor = node.walk();
                let children: Vec<_> = node.children(&mut cursor).collect();
                open.extend(children.into_iter().rev());
            }
        }
    }

    /// The comments before anything else (`addFoldsForFileHeader`). Outside Java, those that a blank line sets apart: the
    /// rest is about what comes next.
    fn find_header(&mut self, root: Node) {
        if !C_LIKE.contains(&self.language) {
            return;
        }
        let mut cursor = root.walk();
        let mut comments = Vec::new();
        let mut next = None;
        for child in root.children(&mut cursor) {
            if !self.is_comment(child) {
                if child.kind() == "php_tag" {
                    continue;
                }
                next = Some(child.start_byte());
                break;
            }
            comments.push(self.range(child));
        }
        let Some(next) = next else { return };
        if self.language != "java" {
            let after = |i: usize| comments.get(i + 1).map_or(next, |next: &Range<usize>| next.start);
            let last = (0..comments.len()).rfind(|&i| self.text(comments[i].end..after(i)).matches('\n').count() > 1);
            comments.truncate(last.map_or(0, |last| last + 1));
        }
        if let (Some(first), Some(last)) = (comments.first(), comments.last()) {
            self.add_lines(first.start..last.end, Some(FoldKind::FileHeader), "/.../");
        }
    }

    fn is_blank_token(&self, node: Node) -> bool {
        self.text(node.byte_range()).trim().is_empty()
    }

    /// Each comment, those of one line with the ones after them (`CommentFoldingUtil`).
    fn comments(&mut self, children: &[Node]) {
        if matches!(self.language, "toml" | "html" | "xml" | "markdown") {
            return;
        }
        let mut i = 0;
        while i < children.len() {
            let first = i;
            i += 1;
            let range = self.range(children[first]);
            if !self.is_comment(children[first]) || self.markers.contains(&range.start) {
                continue;
            }
            let text = self.text(range.clone());
            if text.starts_with("/**") && text.len() > 4 && self.language != "json" {
                self.add(range.clone(), Some(FoldKind::DocComment), self.doc_placeholder(&range));
                continue;
            }
            if is_block_comment(text) {
                self.add(range, Some(FoldKind::Comment), "/*...*/");
                continue;
            }
            if self.language == "bash" && text.starts_with("#!") {
                continue;
            }
            let is_doc = |text: &str| text.starts_with("///") || text.starts_with("//!");
            let (mut end, mut count) = (range.end, 1);
            let mut blank = 0;
            for next in &children[i..] {
                if self.is_blank_token(*next) {
                    i += 1;
                    blank += 1;
                    continue;
                }
                let next_range = self.range(*next);
                let next_text = self.text(next_range.clone());
                let breaks = self.text(end..next_range.start).matches('\n').count();
                if !self.is_comment(*next)
                    || is_block_comment(next_text)
                    || is_doc(next_text) != is_doc(text)
                    || self.markers.contains(&next_range.start)
                    || self.language == "yaml" && breaks > 1
                {
                    break;
                }
                (end, count, blank) = (next_range.end, count + 1, 0);
                i += 1;
            }
            i -= blank;
            let doc = is_doc(text);
            let placeholder = match self.language {
                "yaml" => "# ...".to_owned(),
                "python" => DOTS.to_owned(),
                "bash" => format!("{}{DOTS}", text[1..].trim()),
                _ if doc => format!("{text} {DOTS}"),
                _ if text.starts_with('#') => "#...".to_owned(),
                _ => "//...".to_owned(),
            };
            if count > if self.language == "yaml" { 2 } else { 1 } {
                self.add_lines(range.start..end, Some(if doc { FoldKind::DocComment } else { FoldKind::Comment }), placeholder);
            }
        }
    }

    /// `getDocCommentPlaceholderText`: with its first line, or the second if there is nothing on that.
    fn doc_placeholder(&self, range: &Range<usize>) -> String {
        let first = self.line(range.start);
        let line = |line: usize, prefix: &str| {
            let start = self.lines.get(line)?;
            let end = self.line_end(line);
            if line > first && end > range.end {
                return None;
            }
            let mut text = self.text((*start).max(range.start)..end.min(range.end));
            if let Some((before, _)) = text.split_once("*/") {
                text = before.trim();
            }
            Some(text.split_once(prefix).map_or(text, |(_, after)| after))
        };
        let lines = [(first, "/**"), (first + 1, "*")];
        let mut header = "";
        for (at, prefix) in lines {
            let Some(text) = line(at, prefix) else { break };
            if !text.trim().is_empty() {
                header = text;
                break;
            }
        }
        let blank = |c: &char| !c.is_whitespace();
        let all: String = (first..=self.line(range.end)).map_while(|at| line(at, if at == first { "/**" } else { "*" })).collect();
        let rest = if all.chars().filter(blank).eq(header.chars().filter(blank)) { "" } else { DOTS };
        if header.is_empty() { format!("/**{rest}*/") } else { format!("/**{header} {rest}*/") }
    }

    /// More than one import in a row (`addFoldsForImports`).
    fn imports(&mut self, children: &[Node]) {
        let mut run: Option<(Range<usize>, usize)> = None;
        for node in children.iter().copied().map(Some).chain([None]) {
            match node {
                Some(node) if is_import(self.language, node) => {
                    let range = self.range(node);
                    run = Some(run.map_or((range.clone(), 1), |(run, count)| (run.start..range.end, count + 1)));
                }
                Some(node) if self.is_comment(node) || self.is_blank_token(node) => {}
                _ => {
                    if let Some((range, _)) = run.take().filter(|(_, count)| *count > 1) {
                        let (start, placeholder) = if self.language == "python" {
                            (range.start, "import ...")
                        } else {
                            let word = self.text(range.clone()).find(char::is_whitespace).map_or(0, |space| space + 1);
                            (range.start + word, DOTS)
                        };
                        self.add_lines(start..range.end, Some(FoldKind::Imports), placeholder);
                    }
                }
            }
        }
    }

    /// Code blocks, bodies and arrays.
    fn brackets(&mut self, node: Node) {
        if self.language == "go"
            && node.kind() == "import_spec_list"
            && let Some((open, close)) = brackets(node)
        {
            self.add_lines(open.end_byte()..close.start_byte(), Some(FoldKind::Imports), DOTS);
            return;
        }
        let Some((open, _)) = brackets(node) else { return };
        let is_method = node.parent().is_some_and(|parent| {
            let kind = parent.kind();
            ["function", "method", "constructor", "destructor"].iter().any(|name| kind.contains(name))
                && !["expression", "arrow", "literal", "lambda", "closure"].iter().any(|name| kind.contains(name))
        });
        let kind = (open.kind() == "{" && is_method).then_some(FoldKind::Method);
        match open.kind() {
            "{" => self.add_lines(self.range(node), kind, BLOCK),
            "[" => self.add_lines(self.range(node), None, "[...]"),
            _ => {}
        }
    }

    fn java(&mut self, node: Node) {
        let range = self.range(node);
        let parent = node.parent();
        let parent_kind = parent.map_or("", |parent| parent.kind());
        match node.kind() {
            "class_body" | "interface_body" | "enum_body" | "annotation_type_body" => {
                let file = parent.and_then(|parent| parent.parent()).filter(|file| file.kind() == "program");
                let types = ["class_declaration", "interface_declaration", "enum_declaration", "record_declaration"];
                let is_only = file.is_some_and(|file| named_count(file, &types) + named_count(file, &["annotation_type_declaration"]) == 1);
                if !is_only {
                    self.add_longer(range, None, BLOCK);
                }
            }
            "module_body" => self.add_longer(range, None, BLOCK),
            "block" | "constructor_body" => {
                let placeholder = if node.named_child_count() == 0 { "{}" } else { BLOCK };
                match parent_kind {
                    "method_declaration"
                    | "constructor_declaration"
                    | "compact_constructor_declaration"
                    | "static_initializer"
                    | "class_body" => self.add_longer(range, Some(FoldKind::Method), placeholder),
                    "lambda_expression" => self.add_longer(range, None, placeholder),
                    _ if node.named_child_count() > 0 => self.add_lines(range, None, placeholder),
                    _ => {}
                }
            }
            "switch_block" if node.named_child_count() > 0 => self.add_lines(range, None, BLOCK),
            "annotation_argument_list" => self.add_lines(range, None, "(...)"),
            "formal_parameters" if parent_kind == "record_declaration" => self.add_lines(range, None, "(...)"),
            "string_literal" if self.text(range.clone()).starts_with("\"\"\"") => {
                let value = self.text(range.start + 3..range.end.saturating_sub(3));
                let first = value.trim_start_matches([' ', '\t', '\r']).trim_start_matches('\n').lines().next().unwrap_or_default();
                self.add_lines(range, None, format!("\"\"\"{}{DOTS}", first.trim()));
            }
            _ => {}
        }
    }

    fn json(&mut self, node: Node) {
        let range = self.range(node);
        match node.kind() {
            "object" => self.add_lines(range, None, format!("{{ {} }}", plural(named_count(node, &["pair"]), "key"))),
            "array" => {
                let count = node.named_child_count() - named_count(node, &["comment"]);
                self.add_lines(range, None, format!("[ {} ]", plural(count, "element")));
            }
            _ => {}
        }
    }

    fn toml(&mut self, node: Node, children: &[Node]) {
        let values = node.named_child_count() - named_count(node, &["comment"]);
        match node.kind() {
            "table" | "table_array_element" => {
                let header = children.iter().find(|child| matches!(child.kind(), "]" | "]]"));
                let last = children.iter().rfind(|child| child.kind() == "pair");
                if let (Some(header), Some(last)) = (header, last) {
                    self.add(header.end_byte()..self.range(*last).end, None, BLOCK);
                }
            }
            "inline_table" if values > 0 => self.add(self.range(node), None, BLOCK),
            "array" if values > 0 => self.add(self.range(node), None, "[...]"),
            _ => {}
        }
    }

    fn bash(&mut self, node: Node, children: &[Node]) {
        let range = self.range(node);
        match node.kind() {
            "compound_statement" if children.first().is_some_and(|first| first.kind() == "{") => self.add(range, None, BLOCK),
            "do_group" => self.add(range, None, "do...done"),
            "heredoc_body" => {
                let first = self.text(range.clone()).lines().next().unwrap_or_default().trim();
                self.add(range, None, format!("{first}{DOTS}"));
            }
            _ => {}
        }
    }

    /// A mapping or a sequence, through the nodes around it.
    fn compound<'t>(&self, node: Node<'t>) -> Option<Node<'t>> {
        match node.kind() {
            "block_mapping" | "flow_mapping" | "block_sequence" | "flow_sequence" => Some(node),
            "block_node" | "flow_node" => {
                let mut cursor = node.walk();
                node.named_children(&mut cursor).find_map(|child| self.compound(child))
            }
            _ => None,
        }
    }

    /// `YAMLFoldingBuilder.normalizePlaceHolderText`.
    fn abbreviated(text: &str) -> String {
        const LIMIT: usize = 20;
        shorten(text, LIMIT, LIMIT / 2, "\u{2026}")
    }

    fn yaml_placeholder(&self, node: Node) -> String {
        match node.kind() {
            "block_mapping" | "flow_mapping" => {
                format!("{{{}}}", plural(named_count(node, &["block_mapping_pair", "flow_pair", "flow_node"]), "key"))
            }
            "block_sequence" => format!("<{}>", plural(named_count(node, &["block_sequence_item"]), "item")),
            "flow_sequence" => format!("[{}]", plural(named_count(node, &["flow_node", "flow_pair"]), "item")),
            _ => DOTS.to_owned(),
        }
    }

    fn yaml(&mut self, node: Node, children: &[Node]) {
        let range = self.range(node);
        match node.kind() {
            "stream" => {
                let documents: Vec<_> = children.iter().filter(|child| child.kind() == "document").collect();
                if documents.len() > 1 {
                    documents.into_iter().for_each(|document| self.add_lines(self.range(*document), None, "---"));
                }
            }
            "block_mapping_pair" | "flow_pair" => {
                let value = node.child_by_field_name("value").and_then(|value| self.compound(value));
                if let (Some(key), Some(value)) = (node.child_by_field_name("key"), value) {
                    let key = Self::abbreviated(self.text(self.range(key)).trim_matches(['"', '\'']));
                    self.add(range, None, format!("{key}: {}", self.yaml_placeholder(value)));
                }
            }
            "block_sequence_item" => {
                if let Some(value) = children.iter().find_map(|child| self.compound(*child)) {
                    self.add(range, None, format!("- {}", self.yaml_placeholder(value)));
                }
            }
            "block_scalar" => {
                let text = self.text(range.clone());
                let lines: Vec<_> = text.lines().skip(1).map(str::trim).collect();
                let value = lines.join(if text.starts_with('|') { "\n" } else { " " });
                self.add_lines(range, None, Self::abbreviated(&value));
            }
            "plain_scalar" | "double_quote_scalar" | "single_quote_scalar" => {
                let text = self.text(range.clone());
                let text = if node.kind() == "plain_scalar" { text } else { text.trim_matches(['"', '\'']) };
                let value: Vec<_> = text.lines().map(str::trim).collect();
                self.add_lines(range, None, Self::abbreviated(&value.join(" ")));
            }
            _ => {}
        }
    }

    fn markdown(&mut self, node: Node) {
        let range = self.range(node);
        let text = self.text(range.clone());
        let short = |text: &str| shorten(text, 30, 5, DOTS);
        let parent = node.parent().map_or("", |parent| parent.kind());
        match node.kind() {
            "minus_metadata" | "plus_metadata" => {
                let words: Vec<_> = text.split_whitespace().collect();
                self.add_lines(range, Some(FoldKind::FrontMatter), shorten(&words.join(" "), 30, 0, DOTS));
            }
            "section" => {
                let Some(heading) = node.child(0).filter(|child| child.kind().ends_with("_heading")) else { return };
                let level = text.chars().take_while(|c| *c == '#').count();
                let title = shorten(text.lines().next().unwrap_or_default(), 120, 5, DOTS);
                let title = if heading.kind() == "atx_heading" { format!("h{level}: {title}") } else { title };
                self.add_lines(range, None, title);
            }
            // The item it is in, if there is one.
            "list" if parent != "list_item" => {
                let is_ordered = text.starts_with(|c: char| c.is_ascii_digit());
                let name = if is_ordered { "ordered list" } else { "unordered list" };
                self.add_lines(range, None, format!("{name}: {}", short(text)));
            }
            "list_item" if child(node, &["list"]).is_some() => self.add_lines(range, None, short(text)),
            "paragraph" => {
                let is_quote = parent == "block_quote" && node.parent().is_some_and(|quote| named_count(quote, &["paragraph"]) <= 1);
                if !is_quote {
                    self.add_lines(range, None, short(text));
                }
            }
            "block_quote" => self.add_lines(range, None, format!("block quote: {}", short(text))),
            // Of a definition, `[name]: address`.
            "link_destination" => self.link(node),
            "pipe_table" => self.add_lines(range, Some(FoldKind::Table), format!("table: {}", short(text))),
            "fenced_code_block" => self.add_lines(range, Some(FoldKind::CodeFence), short(text)),
            _ => {}
        }
    }

    /// The data of an image given in the text (`getBase64DataRange`).
    fn image_data(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let text = self.text(range.clone());
        let lower = text.to_ascii_lowercase();
        let start = usize::from(text.starts_with('<'));
        let marker = ";base64,";
        let data = lower.get(start..)?.starts_with("data:image/").then(|| lower.find(marker))?? + marker.len();
        let end = text.len() - usize::from(start == 1 && text.ends_with('>'));
        (data < end).then(|| range.start + data..range.start + end)
    }

    fn link(&mut self, node: Node) {
        if node.kind() != "link_destination" {
            return;
        }
        let range = self.range(node);
        if let Some(data) = self.image_data(&range) {
            self.add(data, Some(FoldKind::DataUri), "base64 data");
        } else {
            // `node.textLength > 10`: only a long one is folded at first.
            let kind = (range.len() > 10).then_some(FoldKind::Link);
            self.add(range, kind, DOTS);
        }
    }

    /// Of XML and HTML, and those in JavaScript.
    fn tag(&mut self, node: Node) {
        let range = self.range(node);
        match node.kind() {
            "element" | "script_element" | "style_element" | "jsx_element" | "jsx_self_closing_element" => {
                let Some(start) = markup::opening(node) else { return };
                let Some(name) = markup::name(start) else { return };
                // The attributes on the first line stay.
                let mut from = name.end_byte();
                let mut cursor = start.walk();
                for attribute in start.children(&mut cursor).filter(|child| markup::is_attribute(*child)) {
                    if self.text(from..attribute.start_byte()).contains('\n') {
                        break;
                    }
                    from = attribute.end_byte();
                }
                let to = range.end.saturating_sub(1);
                if from + MIN_TAG_LENGTH < to {
                    self.add_lines(from..to, Some(FoldKind::Tag), DOTS);
                }
            }
            "comment" | "Comment"
                if range.len() > 7 + MIN_TAG_LENGTH && !self.markers.contains(&range.start) && matches!(self.language, "html" | "xml") =>
            {
                self.add_lines(range.start + 4..range.end - 3, None, DOTS);
            }
            "attribute" if self.language == "html" => {
                let name = child(node, &["attribute_name"]).map_or("", |name| self.text(name.byte_range()));
                let value =
                    child(node, &["attribute_value"]).or_else(|| child(child(node, &["quoted_attribute_value"])?, &["attribute_value"]));
                let Some(value) = value.map(|value| value.byte_range()).filter(|value| value.len() > MIN_TAG_LENGTH) else { return };
                if name.eq_ignore_ascii_case("style") {
                    self.add(value, Some(FoldKind::StyleAttribute), DOTS);
                } else if name == "src" && self.text(value.clone()).starts_with("data:") {
                    self.add(value, Some(FoldKind::DataUri), "data:");
                }
            }
            "entity" | "EntityRef" if node.parent().is_none_or(|parent| parent.kind() != "AttValue" && !self.is_raw(parent)) => {
                // `StringUtil.unescapeXmlEntities`.
                let shown = match self.text(range.clone()) {
                    "&amp;" => "&",
                    "&lt;" => "<",
                    "&gt;" => ">",
                    "&quot;" => "\"",
                    "&apos;" | "&#39;" => "'",
                    "&nbsp;" => "\u{a0}",
                    _ => return,
                };
                self.add(range, Some(FoldKind::Entity), shown);
            }
            _ => {}
        }
    }

    /// Elements by their two tags, for a text whose tree has errors, such as one with an unfinished tag.
    fn tag_pairs(&mut self, tags: &Tags) {
        for tag in tags.parts.iter().filter(|tag| !tag.is_end) {
            let end = if tag.is_whole { Some(tag) } else { tag.pair.map(|pair| &tags.parts[pair]) };
            let Some(end) = end.filter(|end| end.is_ended) else { continue };
            // The attributes on the first line stay.
            let mut from = tag.name_range.end;
            let brackets = usize::from(tag.is_ended) + usize::from(self.text(tag.range.clone()).ends_with("/>"));
            let bare = from..tag.range.end.saturating_sub(brackets).max(from);
            for (at, character) in self.text(bare.clone()).char_indices() {
                let at = bare.start + at;
                match character {
                    '\n' if !tag.values.iter().any(|value| value.contains(&at)) => break,
                    _ if character.is_whitespace() => {}
                    _ => from = at + character.len_utf8(),
                }
            }
            let to = end.range.end - 1;
            if from + MIN_TAG_LENGTH < to {
                self.add_lines(from..to, Some(FoldKind::Tag), DOTS);
            }
        }
    }

    fn python(&mut self, node: Node) {
        let range = self.range(node);
        match node.kind() {
            "block" => {
                let Some(parent) = node.parent() else { return };
                let Some(colon) = child(parent, &[":"]) else { return };
                let kind = (parent.kind() == "function_definition").then_some(FoldKind::Method);
                if range.end > colon.end_byte() + 1 {
                    self.add(colon.end_byte()..range.end, kind, DOTS);
                }
            }
            "dictionary"
            | "set"
            | "list"
            | "list_comprehension"
            | "dictionary_comprehension"
            | "set_comprehension"
            | "generator_expression" => {
                if self.has_lines(&range) {
                    self.add(range.start + 1..range.end - 1, None, DOTS);
                }
            }
            "tuple" => self.add_lines(range, None, DOTS),
            "string" => {
                let text = self.text(range.clone());
                let statement = node.parent().filter(|parent| parent.kind() == "expression_statement");
                let is_first =
                    statement.is_some_and(|statement| statement.prev_named_sibling().is_none_or(|before| self.is_comment(before)));
                let holder = statement.and_then(|statement| statement.parent());
                let is_doc = is_first
                    && holder.is_some_and(|holder| {
                        let owner = holder.parent().map_or("", |owner| owner.kind());
                        holder.kind() == "module" || matches!(owner, "function_definition" | "class_definition")
                    });
                let quote = text.find(['"', '\'']).unwrap_or(0);
                let prefix = &text[..quote];
                let quotes = if text[quote..].starts_with("'''") { "'''" } else { "\"\"\"" };
                if !is_doc {
                    self.add_lines(range, None, format!("{prefix}{quotes}{DOTS}{quotes}"));
                } else if text.matches('\n').count() > 1 {
                    let value: Vec<_> = text[quote..].trim_matches(['"', '\'']).trim().lines().collect();
                    let title = if value.len() > 2 && value[1].trim().is_empty() { value[0].trim() } else { "" };
                    self.add(range, Some(FoldKind::DocComment), format!("{prefix}\"\"\"{title}{DOTS}\"\"\""));
                }
            }
            _ => {}
        }
    }

    /// From the end of its first line to its `end`.
    fn ruby(&mut self, node: Node, children: &[Node]) {
        self.brackets(node);
        let Some(end) = children.last().filter(|last| last.kind() == "end" && children.len() > 1) else { return };
        let start = self.line_end(self.line(node.start_byte()));
        let kind = matches!(node.kind(), "method" | "singleton_method").then_some(FoldKind::Method);
        self.add_lines(start..end.start_byte(), kind, DOTS);
    }
}

impl Syntax {
    /// The blocks of code around a byte or ending there, from the innermost out, for Fold Code Block (`JavaCollapseBlockHandler`).
    pub fn code_blocks(&self, rope: &Rope, at: usize) -> Vec<Range<usize>> {
        let Some(tree) = self.tree() else { return Vec::new() };
        // The end of the one before it first.
        let ends = at > 0 && rope.get_byte(at - 1) == Some(b'}');
        let from = if ends { at - 1 } else { at };
        let leaf = tree.root_node().descendant_for_byte_range(from, from + 1);
        let is_code = |node: &Node| {
            let kind = node.kind();
            let names = ["block", "compound_statement", "constructor_body", "switch_body"];
            names.iter().any(|name| kind.contains(name)) && brackets(*node).is_some_and(|(open, _)| open.kind() == "{")
        };
        let around = std::iter::successors(leaf, |node| node.parent()).filter(is_code).map(|node| node.byte_range());
        around.filter(|range| range.start <= at && at <= range.end).collect()
    }

    /// What can be folded, in any order; two parts can overlap. None until the text is parsed. For a background thread.
    pub fn folds(&self, rope: &Rope) -> Vec<Fold> {
        let text = rope.to_string();
        let lines: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
        let mut found = Vec::new();
        for_each_tree(self, rope, |language, tree| {
            // In Markdown, a code fence is folded as a whole.
            if self.language().name == "markdown" && !language.starts_with("markdown") {
                return;
            }
            let (markers, seen) = (HashSet::new(), HashSet::new());
            let mut finder = Finder { language, text: &text, lines: &lines, markers, seen, found: std::mem::take(&mut found) };
            finder.find(tree.root_node());
            if tree.root_node().has_error()
                && language == self.language().name
                && let Some(tags) = self.tags(rope).filter(|_| self.language().is_markup())
            {
                finder.tag_pairs(&tags);
            }
            found = finder.found;
        });
        found
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::Language;

    fn folds(name: &str, text: &str) -> Vec<(String, String)> {
        let rope = Rope::from_str(text);
        let syntax = Syntax::new(Language::for_path(Path::new(name)).unwrap());
        assert!(syntax.parse(&rope, None));
        let mut found = syntax.folds(&rope);
        found.sort_by_key(|fold| (fold.range.start, fold.range.end));
        found.into_iter().map(|fold| (text[fold.range].to_owned(), fold.placeholder)).collect()
    }

    /// What is folded with its placeholder, for each of them.
    fn shown(name: &str, text: &str) -> Vec<String> {
        folds(name, text).into_iter().map(|(folded, placeholder)| format!("{} > {placeholder}", folded.lines().next().unwrap())).collect()
    }

    #[test]
    fn markup_with_an_unfinished_tag() {
        let text = "<a b=\"c\"\n   d=\"e\">\n  <f>\n    g\n  </f>\n  <h\n</a>\n";
        let expected = ["\n   d=\"e\">\n  <f>\n    g\n  </f>\n  <h\n</a", ">\n    g\n  </f"];
        for name in ["a.xml", "a.html"] {
            assert_eq!(folds(name, text).into_iter().map(|(folded, _)| folded).collect::<Vec<_>>(), expected, "{name}");
        }
    }

    #[test]
    fn java() {
        let text = "/*\n * Licence\n */\nimport a.B;\nimport a.C;\n\n/**\n * Doc.\n * More.\n */\nclass A {\n  void f() {\n    if (a) {\n      b();\n    }\n  }\n  // one\n  // two\n}\n";
        let expected = ["/* > /.../", "a.B; > ...", "/** > /** Doc. ...*/", "{ > {...}", "{ > {...}", "// one > //..."];
        // The only class of a file isn't folded.
        assert_eq!(shown("A.java", text), expected);
        assert_eq!(shown("A.java", &format!("{text}class B {{\n  int a;\n}}\n")).len(), expected.len() + 2);
    }

    #[test]
    fn regions_named_by_comments() {
        let text =
            "//region One\nlet a;\n// <editor-fold desc=\"Two\" defaultstate=\"collapsed\">\nlet b;\n// </editor-fold>\n//endregion\n";
        assert_eq!(shown("a.ts", text), ["//region One > One", "// <editor-fold desc=\"Two\" defaultstate=\"collapsed\"> > Two"]);
        assert_eq!(shown("a.html", "<!-- region A -->\n<p></p>\n<!-- endregion -->\n"), [" region A --> > A"]);
    }

    #[test]
    fn data() {
        assert_eq!(shown("a.json", "{\n  \"a\": [\n    1,\n    2\n  ]\n}"), ["{ > { 1 key }", "[ > [ 2 elements ]"]);
        assert_eq!(shown("a.yaml", "a:\n  - b\n  - c: 1\n    d: 2\n"), ["a: > a: <2 items>", "- c: 1 > - {2 keys}"]);
        assert_eq!(shown("a.toml", "[a]\nb = 1\n\n[c]\n"), [" > {...}"]);
    }

    #[test]
    fn markup() {
        let html = "<div class=\"a\"\n  id=\"b\">\n  <p style=\"color: red\">&amp;</p>\n</div>\n<style>\n  a {\n    b: c;\n  }\n</style>\n";
        let expected = [" > ...", "color: red > ...", "&amp; > &", "> > ...", "{ > {...}"];
        assert_eq!(shown("a.html", html), expected);
        assert_eq!(shown("a.html", "<title>a &amp; b</title><textarea>&lt;</textarea>"), [""; 0]);
        let markdown = "# One\n\nText\n\n## Two\n\n- a\n- b\n\n[c](https://example.com)\n\n[d]: https://a.b\n";
        let links = ["https://example.com > ...", "https://a.b > ..."];
        let expected = [&["# One > h1: # One", "## Two > h2: ## Two", "- a > unordered list: - a\n- b"][..], &links].concat();
        assert_eq!(shown("a.md", markdown), expected);
    }

    #[test]
    fn blocks_without_brackets() {
        assert_eq!(shown("a.py", "import a\nimport b\n\ndef f():\n    return 1\n"), ["import a > import ...", " > ..."]);
        assert_eq!(shown("a.sh", "for a in b; do\n  c\ndone\n"), ["do > do...done"]);
        assert_eq!(folds("a.rb", "def a\n  b\nend\n"), [("\n  b\n".to_owned(), "...".to_owned())]);
    }
}
