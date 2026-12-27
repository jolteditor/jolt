// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/PsiFileBreadcrumbsCollector.java
// - java/java-impl/src/com/intellij/lang/java/JavaBreadcrumbsInfoProvider.java
// - java/java-psi-api/src/com/intellij/psi/util/PsiExpressionTrimRenderer.java (visitLambdaExpression)
// - json/backend/src/com/intellij/json/breadcrumbs/JsonBreadcrumbsProvider.java
// - python/python-navigation/src/com/jetbrains/python/breadcrumbs/PyBreadcrumbsInfoProvider.kt
// - xml/impl/src/com/intellij/xml/breadcrumbs/XmlLanguageBreadcrumbsInfoProvider.java
// - xml/xml-psi-impl/src/com/intellij/xml/util/HtmlUtil.java (getTagPresentation)
// - xml/xml-parser/src/com/intellij/xml/util/BasicHtmlUtil.java (AUTO_CLOSE_BY_OPENING_TAG)
// - plugins/yaml/backend/src/breadcrumbs/YAMLBreadcrumbsInfoProvider.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/breadcrumbs/MarkdownBreadcrumbsProvider.kt

//! What a place in a file is in: a method in its class, a value under its keys.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Node;

use crate::elements::{is_attached, near};
use crate::markup::VOID_ELEMENTS;
use crate::place::is_function;
use crate::scopes::{is_lambda, is_member, name};
use crate::separators::{Declared, declared_as};
use crate::{Syntax, elements, for_each_tree_in};

/// A part of a file that breadcrumbs name, in bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    /// `getElementInfo`.
    pub text: String,
    /// `getElementTooltip`.
    pub tooltip: Option<String>,
    /// Where a click leads: to its name (`PsiElement.getTextOffset`).
    pub start: usize,
    pub range: Range<usize>,
    pub part: CrumbPart,
}

/// What a crumb is for those who do more with it than show its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrumbPart {
    /// A key of a JSON or YAML file.
    Key(String),
    /// An item of a list in one, by its index.
    Item(usize),
    /// An HTML or XML element, by its tag.
    Tag(String),
    Other,
}

/// `JsonQualifiedNameProvider.generateQualifiedName`: how the last of `parts` is reached in a JSON file, as "a.b[0]".
pub fn json_name(parts: &[CrumbPart]) -> String {
    let name: String = parts
        .iter()
        .filter_map(|part| match part {
            CrumbPart::Key(key) => Some(format!(".{key}")),
            CrumbPart::Item(index) => Some(format!("[{index}]")),
            _ => None,
        })
        .collect();
    let root = if name.starts_with('[') { "$" } else { "" };
    format!("{root}{}", name.strip_prefix('.').unwrap_or(&name))
}

/// The same as a JSON pointer, as "/a/b/0" (`JsonPointerUtil.escapeForJsonPointer`).
pub fn json_pointer(parts: &[CrumbPart]) -> String {
    let step = |part: &CrumbPart| match part {
        CrumbPart::Key(key) if key.trim().is_empty() => Some(format!("/{}", key.replace(' ', "%20"))),
        CrumbPart::Key(key) => Some(format!("/{}", key.replace('~', "~0").replace('/', "~1"))),
        CrumbPart::Item(index) => Some(format!("/{index}")),
        _ => None,
    };
    parts.iter().filter_map(step).collect()
}

/// `YAMLUtil.getConfigFullName`: the keys that lead to the last of `parts` in a YAML file, each with the index in its list. In
/// a list of lists only the innermost index counts.
pub fn yaml_name(parts: &[CrumbPart]) -> String {
    let mut names = Vec::new();
    let mut item = None;
    for part in parts.iter().rev() {
        match part {
            CrumbPart::Key(key) => names.push(key.clone() + &item.take().map(|index| format!("[{index}]")).unwrap_or_default()),
            CrumbPart::Item(index) => item = item.or(Some(index)),
            _ => {}
        }
    }
    names.reverse();
    names.join(".")
}

/// How much Python's crumbs and their tooltips show (`Helper.elementInfo`, `elementTooltip`).
const PYTHON_TEXT: usize = 32;
const PYTHON_TOOLTIP: usize = 96;
/// `SCALAR_MAX_LENGTH` of YAML's.
const SCALAR: usize = 20;

impl Syntax {
    /// `computeCrumbs`: those around a place, the outermost first.
    pub fn crumbs(&self, rope: &Rope, offset: usize) -> Vec<Crumb> {
        let middle = self.crumbs_at(rope, offset);
        // `findStartElement`: as with braces, what ends before the caret counts too, with spaces and tabs between.
        let Some(last) = offset.checked_sub(1) else { return middle };
        let is_blank = |at: &usize| matches!(rope.get_byte(*at), Some(b' ' | b'\t'));
        let left = self.crumbs_at(rope, (0..offset).rev().find(|at| !is_blank(at)).unwrap_or(last));
        let is_inside = || middle.last().is_none_or(|outer| left[..left.len() - 1].contains(outer));
        if !left.is_empty() && is_inside() { left } else { middle }
    }

    /// Those that the character at `offset` is in.
    fn crumbs_at(&self, rope: &Rope, offset: usize) -> Vec<Crumb> {
        let mut found = Vec::new();
        for_each_tree_in(self, rope, &(offset..offset + 1), |language, tree| {
            let source = Source { rope, language };
            if language == "markdown" {
                found.extend(source.headers(tree.root_node(), offset));
                return;
            }
            // What ends with empty lines in YAML is around what is before them.
            let is_blank = |at: &usize| language == "yaml" && rope.get_byte(*at).is_some_and(|byte| byte.is_ascii_whitespace());
            let at = (0..=offset).rev().find(|at| !is_blank(at)).unwrap_or(offset);
            let Some(innermost) = tree.root_node().descendant_for_byte_range(at, at + 1) else { return };
            let mut cursor = innermost.walk();
            // Between its children, or in the last of them.
            let next = cursor.goto_first_child_for_byte(offset).map(|_| cursor.node());
            let around = std::iter::successors(Some(innermost), |node| node.parent());
            let mut inside: Vec<Crumb> = next
                .into_iter()
                .chain(around)
                .filter_map(|node| {
                    // The comments and attributes of a declaration are in it.
                    let owner = std::iter::successors(Some(node), |node| node.next_named_sibling()).find(|node| !is_attached(*node))?;
                    source.crumb(owner, offset).filter(|crumb| crumb.range.contains(&offset))
                })
                .collect();
            inside.reverse();
            found.extend(inside);
        });
        found.dedup();
        found
    }
}

struct Source<'a> {
    rope: &'a Rope,
    language: &'static str,
}

impl Source<'_> {
    /// The crumb of a node, if it has one.
    fn crumb(&self, node: Node, offset: usize) -> Option<Crumb> {
        if !node.is_named() {
            return None;
        }
        match self.language {
            "json" => self.in_json(node),
            "yaml" => self.in_yaml(node),
            "python" => self.in_python(node),
            "html" | "xml" => self.in_markup(node),
            "css" => self.in_css(node),
            "bash" | "toml" => None,
            _ => self.in_code(node, offset),
        }
    }

    fn named(&self, node: Node, text: String) -> Option<Crumb> {
        Some(Crumb { text, tooltip: None, start: name(node).start_byte(), range: self.range(node), part: CrumbPart::Other })
    }

    fn range(&self, node: Node) -> Range<usize> {
        elements::range(node, &|at| self.rope.get_byte(at))
    }

    fn text(&self, range: Range<usize>) -> String {
        self.rope.get_byte_slice(range).map(|text| text.to_string()).unwrap_or_default()
    }

    fn text_of(&self, node: Node) -> String {
        self.text(self.range(node))
    }

    /// `JsonProperty`, or an item of an array by its index.
    fn in_json(&self, node: Node) -> Option<Crumb> {
        if node.kind() == "pair" {
            let key = unescaped(unquoted(&self.text_of(node.child_by_field_name("key")?)));
            return Some(Crumb { part: CrumbPart::Key(key.clone()), ..self.named(node, key)? });
        }
        let index = place_in(node, node.parent().filter(|parent| parent.kind() == "array")?)?.0;
        Some(Crumb { part: CrumbPart::Item(index), ..self.named(node, index.to_string())? })
    }

    fn in_yaml(&self, node: Node) -> Option<Crumb> {
        let numbered = |what: &str, parent: Node| {
            let (index, count) = place_in(node, parent)?;
            Some((format!("{what} {}/{count}", index + 1), if what == "Item" { CrumbPart::Item(index) } else { CrumbPart::Other }))
        };
        let (text, part) = match node.kind() {
            "document" => numbered("Document", node.parent()?)?,
            "block_mapping_pair" | "flow_pair" => {
                let key = node.child_by_field_name("key").map(|key| self.scalar(key)).unwrap_or_default();
                (format!("{key}:"), CrumbPart::Key(key))
            }
            "block_sequence_item" => numbered("Item", node.parent()?)?,
            // They are parts of the value after them.
            "tag" | "anchor" => {
                let mut after = std::iter::successors(node.next_named_sibling(), |node| node.next_named_sibling());
                return self.in_yaml(after.find(|node| !matches!(node.kind(), "tag" | "anchor" | "comment"))?);
            }
            "plain_scalar" | "single_quote_scalar" | "double_quote_scalar" | "block_scalar" => {
                let owner = node.parent()?;
                // `? key` is one, `key:` is none.
                let is_key =
                    |pair: Node| pair.child_by_field_name("key") == Some(owner) && pair.child(0).is_some_and(|first| first.kind() != "?");
                if owner.parent().is_some_and(is_key) {
                    return None;
                }
                let (start, mut end) = (owner.start_byte(), self.range(node).end);
                if node.kind() == "block_scalar" {
                    end = self.end_of_block(end);
                }
                let text = first(&self.scalar(node), SCALAR);
                return Some(Crumb { text, tooltip: None, start, range: start..end, part: CrumbPart::Other });
            }
            _ => numbered("Item", node.parent().filter(|parent| parent.kind() == "flow_sequence")?)?,
        };
        let mut crumb = self.named(node, text)?;
        crumb.range.end = self.end_in_yaml(node);
        crumb.part = part;
        Some(crumb)
    }

    /// The comments after a value are its if they are as far to the right as what is in it, or on its line. The grammar has
    /// all of them in the innermost one.
    fn end_in_yaml(&self, node: Node) -> usize {
        let last = std::iter::successors(Some(node), |node| last_but_comments(*node)).last().unwrap_or(node);
        let mut end = self.range(last).end;
        if last.kind() == "block_scalar" {
            end = self.end_of_block(end);
        }
        let mut open = Some(node);
        let entries = loop {
            match open {
                Some(node) if matches!(node.kind(), "block_mapping" | "block_sequence") => break node,
                Some(node) => open = last_but_comments(node),
                None => return end,
            }
        };
        let column = entries.start_position().column;
        loop {
            let blank = |at: &usize| self.rope.get_byte(*at).is_some_and(|byte| byte.is_ascii_whitespace());
            let next = (end..).find(|at| !blank(at)).unwrap_or(end);
            let line = self.rope.byte_to_line(next.min(self.rope.len_bytes()));
            let is_beside = line == self.rope.byte_to_line(end) || next - self.rope.line_to_byte(line) >= column;
            if self.rope.get_byte(next) != Some(b'#') || !is_beside {
                return end;
            }
            end = next + self.rope.byte_slice(next..self.rope.line_to_byte(line + 1)).to_string().trim_end().len();
        }
    }

    /// The empty lines after a block's text are in it, but for the last line break, unless the file ends there.
    fn end_of_block(&self, end: usize) -> usize {
        let blank = |at: &usize| self.rope.get_byte(*at).is_some_and(|byte| byte.is_ascii_whitespace());
        let next = (end..).find(|at| !blank(at)).unwrap_or(end);
        if next == self.rope.len_bytes() {
            return next;
        }
        (end..next).rev().find(|at| self.rope.get_byte(*at) == Some(b'\n')).unwrap_or(end)
    }

    /// `YAMLScalar.getTextValue`.
    fn scalar(&self, node: Node) -> String {
        if node.kind() == "block_scalar" {
            return self.block_text(node);
        }
        let text = self.text_of(node);
        let is_escaped = text.starts_with('"');
        let text = text.lines().map(str::trim).collect::<Vec<_>>().join(" ");
        let text = unquoted(&text);
        if is_escaped { unescaped(text) } else { text.replace("''", "'") }
    }

    /// `YAMLBlockScalarImpl`: without its indent, folded after `>`, and with the line breaks at its end as it says.
    fn block_text(&self, node: Node) -> String {
        let end = self.range(node).end;
        let text = self.text(node.start_byte()..end);
        let mut lines = text.lines();
        let header = lines.next().unwrap_or_default().split('#').next().unwrap_or_default();
        let lines: Vec<&str> = lines.collect();
        let filled = lines.iter().filter(|line| !line.trim().is_empty());
        let indent = header.chars().find_map(|char| char.to_digit(10)).map(|indent| indent as usize);
        let indent = indent.or_else(|| filled.map(|line| line.len() - line.trim_start().len()).min()).unwrap_or(0);
        let lines: Vec<&str> = lines.iter().map(|line| line.get(indent..).unwrap_or_default()).collect();
        let mut found = String::new();
        for (index, line) in lines.iter().enumerate() {
            let before = index.checked_sub(1).map(|index| lines[index]);
            let is_folded = |line: &str| !line.is_empty() && !line.starts_with(' ');
            match before {
                Some(before) if header.starts_with('>') && is_folded(before) && is_folded(line) => found.push(' '),
                // The line break before an empty line is the folded one.
                Some(before) if header.starts_with('>') && is_folded(before) && line.is_empty() => {}
                Some(_) => found.push('\n'),
                None => {}
            }
            found.push_str(line);
        }
        let breaks = self.text(end..self.end_of_block(end)).matches('\n').count();
        let breaks = match header {
            _ if breaks == 0 || header.contains('-') => 0,
            _ if header.contains('+') => breaks + 1,
            _ => 1,
        };
        found + &"\n".repeat(breaks)
    }

    /// `HELPERS`: definitions and the parts of statements, each up to the next part.
    fn in_python(&self, node: Node) -> Option<Crumb> {
        let field = |name: &str| node.child_by_field_name(name).map(|child| self.text_of(child));
        let mut cursor = node.walk();
        let is_async = node.children(&mut cursor).any(|child| child.kind() == "async");
        let mut end = None;
        let whole = |field: &str| node.child_by_field_name(field).map(|body| self.range(body).end);
        let (text, start) = match node.kind() {
            // Its definition's: what is around it are its decorators.
            "class_definition" | "function_definition" if node.parent()?.kind() == "decorated_definition" => return None,
            "decorated_definition" => {
                let definition = node.child_by_field_name("definition")?;
                (self.python_definition(definition), name(definition).start_byte())
            }
            "class_definition" | "function_definition" => (self.python_definition(node), name(node).start_byte()),
            "lambda" => {
                let mut cursor = node.walk();
                let parameters = node.child_by_field_name("parameters");
                let parameters: Vec<String> = parameters
                    .iter()
                    .flat_map(|parameters| parameters.named_children(&mut cursor).collect::<Vec<_>>())
                    .map(|parameter| self.text_of(parameter.child_by_field_name("name").unwrap_or(parameter)))
                    .collect();
                (format!("lambda ({})", parameters.join(", ")), node.start_byte())
            }
            kind => {
                let text = match kind {
                    "try_statement" => {
                        end = whole("body");
                        "try".to_owned()
                    }
                    "except_clause" | "except_group_clause" => {
                        let caught = node.named_child(0).filter(|child| child.kind() != "block");
                        caught.map_or("except".to_owned(), |caught| format!("except {}", self.python_alias(caught)))
                    }
                    "finally_clause" => "finally".to_owned(),
                    "else_clause" => "else".to_owned(),
                    "if_statement" | "elif_clause" => {
                        end = whole("consequence");
                        let prefix = if kind == "if_statement" { "if" } else { "elif" };
                        field("condition").map_or(prefix.to_owned(), |condition| format!("{prefix} {condition}"))
                    }
                    "for_statement" => {
                        end = whole("body");
                        let prefix = if is_async { "async for" } else { "for" };
                        let parts = field("left").zip(field("right"));
                        parts.map_or(prefix.to_owned(), |(target, source)| format!("{prefix} {target} in {source}"))
                    }
                    "while_statement" => {
                        end = whole("body");
                        field("condition").map_or("while".to_owned(), |condition| format!("while {condition}"))
                    }
                    "with_statement" => {
                        let mut cursor = node.walk();
                        let clause = node.named_children(&mut cursor).find(|child| child.kind() == "with_clause")?;
                        let mut cursor = clause.walk();
                        let items = clause.named_children(&mut cursor).filter_map(|item| item.child_by_field_name("value"));
                        let items: Vec<String> = items.map(|item| self.python_alias(item)).collect();
                        format!("{} {}", if is_async { "async with" } else { "with" }, items.join(", "))
                    }
                    "pair" => field("key").unwrap_or("key".to_owned()),
                    _ => return None,
                };
                (text, node.start_byte())
            }
        };
        let mut range = self.range(node);
        range.end = end.unwrap_or(range.end);
        let shortened = |length| shortened(&text, length);
        Some(Crumb { text: shortened(PYTHON_TEXT), tooltip: Some(shortened(PYTHON_TOOLTIP)), start, range, part: CrumbPart::Other })
    }

    /// `ClassHelper` and `FunctionHelper`.
    fn python_definition(&self, node: Node) -> String {
        let name = node.child_by_field_name("name").map(|name| self.text_of(name));
        if node.kind() == "class_definition" {
            return name.unwrap_or("class".to_owned());
        }
        let is_async = node.child(0).is_some_and(|child| child.kind() == "async");
        name.map_or("function".to_owned(), |name| format!("{}{name}()", if is_async { "async " } else { "" }))
    }

    /// An expression with the name it is given, if any.
    fn python_alias(&self, node: Node) -> String {
        match (node.kind(), node.named_child(0), node.child_by_field_name("alias")) {
            ("as_pattern", Some(value), Some(alias)) => format!("{} as {}", self.text_of(value), self.text_of(alias)),
            _ => self.text_of(node),
        }
    }

    /// `XmlTag`: its name, in HTML with its ID and classes.
    fn in_markup(&self, node: Node) -> Option<Crumb> {
        if !matches!(node.kind(), "element" | "script_element" | "style_element") {
            return None;
        }
        let (tag, end) = (node.named_child(0)?, node.named_child(node.named_child_count().checked_sub(1)? as u32)?);
        let named = tag.named_child(0).map(|name| self.text_of(name))?;
        let mut cursor = tag.walk();
        let attributes: Vec<Node> =
            tag.named_children(&mut cursor).filter(|child| matches!(child.kind(), "attribute" | "Attribute")).collect();
        let mut text = named.clone();
        if self.language == "html" {
            let value = |name: &str| {
                let is_named =
                    |attribute: &&Node| attribute.named_child(0).is_some_and(|child| self.text_of(child).eq_ignore_ascii_case(name));
                let attribute = attributes.iter().find(is_named)?;
                let value = unquoted(&self.text_of(attribute.named_child(1)?)).to_owned();
                (!value.trim().is_empty()).then_some(value)
            };
            text = named.rsplit(':').next().unwrap_or_default().to_owned();
            text.extend(value("id").map(|id| format!("#{id}")));
            text.extend(value("class").iter().flat_map(|classes| classes.split_whitespace()).map(|class| format!(".{class}")));
        }
        let attributes: String = attributes.iter().map(|attribute| format!(" {}", self.text_of(*attribute))).collect();
        let is_empty = !matches!(end.kind(), "end_tag" | "ETag");
        let tooltip = if is_empty { format!("<{named}{attributes}/>") } else { format!("<{named}{attributes}>...</{named}>") };
        let mut crumb = self.named(node, text)?;
        crumb.tooltip = Some(tooltip);
        if self.language == "html" {
            crumb.range.end = self.end_in_html(node, tag, &named.to_lowercase());
        }
        crumb.part = CrumbPart::Tag(named);
        Some(crumb)
    }

    /// A tag without an end goes on up to the next one that ends it, which the grammar doesn't know for each.
    fn end_in_html(&self, node: Node, tag: Node, name: &str) -> usize {
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        if tag.kind() == "self_closing_tag" || VOID_ELEMENTS.contains(&name) {
            return tag.end_byte();
        }
        if children.last().is_some_and(|last| last.kind() == "end_tag") {
            return node.end_byte();
        }
        // `AUTO_CLOSE_BY_OPENING_TAG`.
        let siblings: &[&str] = match name {
            "optgroup" => &["optgroup"],
            "option" => &["optgroup", "option"],
            "tbody" | "thead" => &["tbody", "tfoot"],
            _ => &[],
        };
        let is_next = |child: &&Node| {
            let name = child.named_child(0).filter(|_| child.kind() == "element").and_then(|tag| tag.named_child(0));
            name.is_some_and(|name| siblings.contains(&self.text_of(name).to_lowercase().as_str()))
        };
        if let Some(next) = children.iter().find(is_next) {
            return next.start_byte();
        }
        let is_blank = |at: &usize| self.rope.get_byte(*at).is_some_and(|byte| byte.is_ascii_whitespace());
        (node.end_byte()..).find(|at| !is_blank(at)).unwrap_or(node.end_byte())
    }

    /// A rule by its selectors, another by its start: there is none for them in `intellij-community`.
    fn in_css(&self, node: Node) -> Option<Crumb> {
        let is_accepted = node.kind() == "rule_set" || node.kind().ends_with("_statement") || node.kind() == "keyframe_block";
        is_accepted.then(|| self.named(node, self.head(node))).flatten()
    }

    /// `MarkdownHeader`s: the one before a place, those in lists and quotes too, and the ones of lower levels before that.
    fn headers(&self, root: Node, offset: usize) -> Vec<Crumb> {
        let mut found: Vec<(u32, Node)> = Vec::new();
        let mut open = vec![root];
        while let Some(node) = open.pop() {
            if node.start_byte() > offset {
                continue;
            }
            if matches!(node.kind(), "atx_heading" | "setext_heading") {
                let mut cursor = node.walk();
                // `atx_h2_marker`, `setext_h1_underline`.
                let marker = node.children(&mut cursor).find(|child| child.kind().contains("_h"));
                let level = marker.and_then(|marker| marker.kind().chars().find_map(|char| char.to_digit(10))).unwrap_or(1);
                while found.last().is_some_and(|(before, _)| *before >= level) {
                    found.pop();
                }
                found.push((level, node));
            }
            let mut cursor = node.walk();
            let is_container = |child: &Node| matches!(child.kind(), "section" | "list" | "list_item" | "block_quote");
            let children = node.named_children(&mut cursor).filter(|child| is_container(child) || child.kind().ends_with("_heading"));
            let from = open.len();
            open.extend(children);
            open[from..].reverse();
        }
        let crumb = |(_, header): (u32, Node)| {
            let content = header.child_by_field_name("heading_content").map(|content| self.text_of(content)).unwrap_or_default();
            let content = content.trim().trim_end_matches('#').trim_end();
            let text = if content.is_empty() { self.text_of(header) } else { content.to_owned() };
            Crumb { text, tooltip: None, start: header.start_byte(), range: self.range(header), part: CrumbPart::Other }
        };
        found.into_iter().map(crumb).collect()
    }

    /// `JavaBreadcrumbsInfoProvider`, for the like of its members and lambdas elsewhere too.
    fn in_code(&self, node: Node, offset: usize) -> Option<Crumb> {
        let kind = node.kind();
        if matches!(kind, "jsx_element" | "jsx_self_closing_element") {
            let tag = if kind == "jsx_element" { node.named_child(0)? } else { node };
            return self.named(node, self.text_of(tag.child_by_field_name("name")?));
        }
        if self.language == "java" {
            // `PsiTypeParameter` is a class, and so is the body of an enum's constant (`PsiEnumConstantInitializer`).
            if kind == "type_parameter" {
                return self.named(node, self.text_of(node.named_child(0)?));
            }
            if let Some(constant) = node.parent().filter(|parent| kind == "class_body" && parent.kind() == "enum_constant") {
                let owner = std::iter::successors(constant.parent(), |node| node.parent()).find(|node| node.kind() == "enum_declaration");
                return self.named(node, format!("new {}", self.text_of(name(owner?))));
            }
        }
        if is_lambda(node) {
            return self.lambda(node);
        }
        let is_constant = matches!(kind, "enum_variant" | "enumerator" | "enum_member_declaration" | "enum_case" | "enum_assignment")
            || kind == "property_identifier" && node.parent().is_some_and(|parent| parent.kind() == "enum_body");
        if !is_constant && kind != "method_elem" && !is_member(node, self.language) {
            return None;
        }
        let mut crumb = self.named(node, String::new())?;
        crumb.range.start = self.with_attached(node).start_byte();
        let named = |node: Node| self.text_of(name(node));
        let is_named = name(node) != node;
        // `UsageViewShortNameLocation`, with `()` for what is called.
        let is_called = is_function(node)
            || matches!(kind, "method_elem" | "function_signature_item" | "function_signature")
            || matches!(kind, "method_signature" | "abstract_method_signature" | "destructor_declaration")
            || node.child_by_field_name("declarator").is_some_and(|declarator| declarator.kind() == "function_declarator");
        crumb.text = match declared_as(node, self.language) {
            _ if kind == "indexer_declaration" => "this[]".to_owned(),
            _ if kind == "operator_declaration" => {
                format!("operator {}()", node.child_by_field_name("operator").map(|operator| self.text_of(operator)).unwrap_or_default())
            }
            _ if is_constant => named(node),
            _ if kind == "impl_item" => {
                // As rust-analyzer names them.
                let of = |field: &str| node.child_by_field_name(field).map(|part| on_one_line(&self.text_of(part)));
                let class = of("type").unwrap_or_default();
                of("trait").map_or(format!("impl {class}"), |of| format!("impl {of} for {class}"))
            }
            _ if is_called && is_named => named(node) + "()",
            Some(Declared::Field) | None => {
                // Each of `int a, b` is one.
                let ones = declared_in(node);
                if ones.len() > 1 {
                    // What is before the first one is its, and what is after the last one that one's.
                    let index = ones.iter().rposition(|one| one.start_byte() <= offset).unwrap_or(0);
                    if index > 0 {
                        crumb.range.start = ones[index].start_byte();
                    }
                    if index + 1 < ones.len() {
                        crumb.range.end = ones[index].end_byte();
                    }
                    crumb.start = name(ones[index]).start_byte();
                    named(ones[index])
                } else if let Some(one) = ones.first() {
                    named(*one)
                } else if is_named {
                    named(node)
                } else {
                    self.head(node)
                }
            }
            // `JavaUsageViewDescriptionProvider`.
            _ if kind == "static_initializer" => "<clinit>".to_owned(),
            _ if kind == "block" => "<init>".to_owned(),
            Some(Declared::FunctionValue) if is_named => named(node) + "()",
            _ if is_named => named(node),
            _ => self.head(node),
        };
        Some(crumb)
    }

    /// `PsiExpressionTrimRenderer`, or `new` and the type of an anonymous class.
    fn lambda(&self, node: Node) -> Option<Crumb> {
        if node.kind() == "object_creation_expression" {
            let class = node.child_by_field_name("type")?;
            let name = if class.kind() == "generic_type" { class.named_child(0)? } else { class };
            let name = self.text_of(name);
            let mut crumb = self.named(node, format!("new {}", name.rsplit('.').next().unwrap_or_default()))?;
            crumb.range.start = class.start_byte();
            return Some(crumb);
        }
        // `const f = () => { … }` has its name.
        if node
            .parent()
            .is_some_and(|parent| matches!(parent.kind(), "variable_declarator" | "field_definition" | "public_field_definition"))
        {
            return None;
        }
        if let Some(name) = node.child_by_field_name("name") {
            return self.named(node, self.text_of(name) + "()");
        }
        let parameters =
            node.child_by_field_name("parameters").filter(|parameters| self.language == "java" && parameters.kind() != "identifier");
        if let Some(parameters) = parameters {
            let mut cursor = parameters.walk();
            let parameters: Vec<String> =
                parameters.named_children(&mut cursor).map(|parameter| on_one_line(&self.text_of(parameter))).collect();
            return self.named(node, format!("({}) -> {{...}}", parameters.join(", ")));
        }
        self.named(node, self.head(node) + " {...}")
    }

    /// What is before a node's body, on one line.
    fn head(&self, node: Node) -> String {
        let mut cursor = node.walk();
        let is_body = |child: &Node| {
            matches!(child.kind(), "block" | "declaration_list" | "do_block" | "keyframe_block_list" | "{" | "(")
                || child.kind().ends_with("_block")
        };
        let body = node.child_by_field_name("body").or_else(|| node.children(&mut cursor).find(is_body));
        let end = body.map_or(self.range(node).end, |body| body.start_byte());
        on_one_line(&self.text(node.start_byte()..end))
    }

    /// The first of the comments and attributes that belong to a declaration, or itself.
    fn with_attached<'b>(&self, node: Node<'b>) -> Node<'b> {
        let byte = |at: usize| self.rope.get_byte(at);
        let starts_line = |node: Node| {
            let before = (0..node.start_byte()).rev().map_while(byte);
            before.take_while(|byte| *byte != b'\n').all(|byte| byte.is_ascii_whitespace())
        };
        let mut first = node;
        while let Some(before) = first.prev_named_sibling()
            && is_attached(before)
            && starts_line(before)
            && near(before, first, &byte)
        {
            first = before;
        }
        first
    }
}

/// What a declaration of several variables or constants declares.
fn declared_in(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    let ones: Vec<Node> = node.children_by_field_name("declarator", &mut cursor).collect();
    if !ones.is_empty() {
        return ones;
    }
    let is_one = |child: &Node| {
        child.kind().ends_with("_declarator")
            || child.kind().ends_with("_spec")
            || matches!(child.kind(), "const_element" | "property_element")
    };
    let mut cursor = node.walk();
    let inner: Vec<Node> = node.named_children(&mut cursor).collect();
    match inner.iter().find(|child| matches!(child.kind(), "variable_declaration" | "var_spec_list")) {
        Some(list) => declared_in(*list),
        None => inner.into_iter().filter(is_one).collect(),
    }
}

/// The last part of something in YAML.
fn last_but_comments(node: Node) -> Option<Node> {
    if node.kind().ends_with("_scalar") {
        return None;
    }
    let last = node.child(node.child_count().checked_sub(1)?);
    std::iter::successors(last, |child| child.prev_sibling()).find(|child| child.kind() != "comment")
}

/// Which of its parent's children a node is, but for comments, and how many there are.
fn place_in(node: Node, parent: Node) -> Option<(usize, usize)> {
    let mut cursor = parent.walk();
    let nodes: Vec<Node> = parent.named_children(&mut cursor).filter(|child| child.kind() != "comment").collect();
    Some((nodes.iter().position(|child| *child == node)?, nodes.len()))
}

fn on_one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn unquoted(text: &str) -> &str {
    let inner = ['"', '\''].iter().find_map(|quote| text.strip_prefix(*quote)?.strip_suffix(*quote));
    inner.unwrap_or(text)
}

/// `StringUtil.unescapeStringCharacters`.
fn unescaped(text: &str) -> String {
    let mut found = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(char) = chars.next() {
        if char != '\\' {
            found.push(char);
            continue;
        }
        found.push(match chars.next() {
            Some('n') => '\n',
            Some('t') => '\t',
            Some('r') => '\r',
            Some('b') => '\u{8}',
            Some('f') => '\u{c}',
            Some('u') => {
                let code: String = chars.by_ref().take(4).collect();
                u32::from_str_radix(&code, 16).ok().and_then(char::from_u32).unwrap_or(char::REPLACEMENT_CHARACTER)
            }
            Some(char) => char,
            None => '\\',
        });
    }
    found
}

/// `StringUtil.first`.
fn first(text: &str, length: usize) -> String {
    match text.char_indices().nth(length) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_owned(),
    }
}

/// `StringUtil.shortenTextWithEllipsis`, with the ellipsis' own sign at the end.
fn shortened(text: &str, length: usize) -> String {
    if text.chars().count() <= length {
        return text.to_owned();
    }
    text.chars().take(length - 1).chain(['…']).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The crumbs at each `‸` of a text, by their texts.
    fn check(language: &str, text: &str, expected: &[&str]) {
        let mut parts = text.split('‸');
        let mut plain = parts.next().unwrap().to_owned();
        let mut places = Vec::new();
        for part in parts {
            places.push(plain.len());
            plain.push_str(part);
        }
        let rope = Rope::from_str(&plain);
        let syntax = Syntax::new(crate::Language::named(language).unwrap());
        assert!(syntax.parse(&rope, None));
        let crumbs = |at: usize| syntax.crumbs(&rope, at).iter().map(|crumb| crumb.text.as_str()).collect::<Vec<_>>().join(" > ");
        let found: Vec<_> = places.into_iter().map(crumbs).collect();
        assert_eq!(found, expected, "{language}");
    }

    #[test]
    fn members_and_lambdas_in_java() {
        let text = "‸class A<‸T> {\n  // o‸ne\n‸  int x = 1,‸ y‸;\n  A(int p) {}\n  void m() {\n    r((a,b) -> {‸ });\n    new b.C<D>() { int q‸; };\n  } ‸\n  enum E { ONE, TWO { void n() {‸} } }\n  static {‸ }\n  {‸ }\n}\n";
        let expected = [
            "A",
            "A > T",
            "A > x",
            "A > x",
            "A",
            "A > y",
            "A > m() > (a, b) -> {...}",
            "A > m() > new C > q",
            "A > m()",
            "A > E > TWO > new E > n()",
            "A > <clinit>",
            "A > <init>",
        ];
        check("java", text, &expected);
    }

    #[test]
    fn keys_and_items() {
        check("json", r#"{"a": {"b\"c": [‸1‸, {"d‸": 2}]}‸}"#, &["a > b\"c > 0", "a > b\"c > 0", "a > b\"c > 1 > d", "a"]);
        let yaml = "a:\n  ‸b: hello ‸world, and more\n---\nc:\n  - ‸- 1\n  # o‸f c\n# n‸one\nd: ‸!!str 'it''s'\ne: >\n  one\n  t‸wo\n\n  three\n‸\n\nf: 1‸\n";
        let expected = [
            "Document 1/2 > a: > b:",
            "Document 1/2 > a: > b: > hello world, and mor...",
            "Document 2/2 > c: > Item 1/1 > Item 1/1",
            "Document 2/2 > c:",
            "Document 2/2",
            "Document 2/2 > d: > it's",
            "Document 2/2 > e: > one two\nthree\n",
            "Document 2/2 > e: > one two\nthree\n",
            "Document 2/2 > f: > 1",
        ];
        check("yaml", yaml, &expected);
    }

    #[test]
    fn names_to_copy() {
        let [a, b, item, deeper] = [CrumbPart::Key("a".into()), CrumbPart::Key("b/~".into()), CrumbPart::Item(0), CrumbPart::Item(2)];
        let parts = [a.clone(), item.clone(), deeper.clone(), b];
        assert_eq!((json_name(&parts), json_pointer(&parts)), ("a[0][2].b/~".into(), "/a/0/2/b~1~0".into()));
        assert_eq!((json_name(&parts[1..]), json_name(&parts[..1])), ("$[0][2].b/~".into(), "a".into()));
        assert_eq!(yaml_name(&[&[CrumbPart::Other][..], &parts].concat()), "a[2].b/~");
        assert_eq!((yaml_name(&[item]), yaml_name(&[a, deeper, CrumbPart::Other])), (String::new(), "a[2]".into()));
        assert_eq!(json_pointer(&[CrumbPart::Key(" ".into())]), "/%20");
    }

    #[test]
    fn tags() {
        let html = "<Div ID=\"i\" class='a  b'>‸\n<br>‸t\n<ul><li‸>a\n‸<li>b</ul>\n<select><option>1<option‸>2</select>\n</div>\n";
        let expected = ["Div#i.a.b", "Div#i.a.b > br", "Div#i.a.b > ul > li", "Div#i.a.b > ul > li", "Div#i.a.b > select > option"];
        check("html", html, &expected);
        check("xml", "<a:b c=\"d\">‸\n<e‸/></a:b>\n", &["a:b", "a:b > e"]);
        let rope = Rope::from_str("<a:b c=\"d\"><e/></a:b>");
        let syntax = Syntax::new(crate::Language::named("xml").unwrap());
        assert!(syntax.parse(&rope, None));
        let tooltips: Vec<_> = syntax.crumbs(&rope, 12).into_iter().filter_map(|crumb| crumb.tooltip).collect();
        assert_eq!(tooltips, ["<a:b c=\"d\">...</a:b>", "<e/>"]);
    }

    #[test]
    fn parts_of_statements_in_python() {
        let text = "@a‸\nclass B:\n  async def c(self):\n    if d and a_name_of_more_than_thirty_two_characters:\n      p‸ass\n    elif e:\n      p‸ass\n    else:\n      p‸ass\n    try:\n      p‸ass\n    except (F, G) as h:\n      p‸ass\n    for i in j:\n      with k() as l, m:\n        n = {'o': lambda p, q=1: ‸r}\n";
        let expected = [
            "B",
            "B > async c() > if d and a_name_of_more_than_th…",
            "B > async c() > elif e",
            "B > async c() > else",
            "B > async c() > try",
            "B > async c() > except (F, G) as h",
            "B > async c() > for i in j > with k() as l, m > 'o' > lambda (p, q)",
        ];
        check("python", text, &expected);
    }

    #[test]
    fn headers_before_a_place() {
        let text = "te‸xt\n\n# A *b*\n\n‸\n\n## C ##\n\n- # D\n\n‸e\n\nF\n===\n\n### G\n\n‸\n";
        check("markdown", text, &["", "A *b*", "D", "F > G"]);
    }

    #[test]
    fn other_languages() {
        let rust = "/// D‸oc\n#[a‸]\nstruct A { x: B‸, }\n‸\nimpl<T> C<T> for D\nwhere T: E {\n  fn f() { h(move |i| { ‸1 }); }\n}\nenum J { K‸ }\n";
        check("rust", rust, &["A", "A", "A > x", "", "impl C<T> for D > f() > move |i| {...}", "J > K"]);
        check(
            "go",
            "type A struct { b‸ int }\nfunc (a A) c() { go func() { ‸1 }() }\nconst (\n  D = 1\n  E‸ = 2\n)\n",
            &["A > b", "c() > func() {...}", "E"],
        );
        let script = "const a = () => { b(function (c) { ‸1 }) }\nclass D { e‸() {} }\nenum F { G‸ }\n";
        check("typescript", script, &["a() > function (c) {...}", "D > e()", "F > G"]);
        check("cpp", "namespace a { struct B { int c, d‸; ~B(); }; int B::e() { r‸; } }\n", &["a > B > d", "a > e()"]);
        check("c_sharp", "class A { int B { g‸et; } int c, d‸; int this[int i] => ‸i; }\n", &["A > B", "A > d", "A > this[]"]);
        check("css", "@media (a) {\n  .b, c { d‸: e }\n}\n", &["@media (a) > .b, c"]);
        check("bash", "f() {\n  g‸\n}\n", &[""]);
    }
}
