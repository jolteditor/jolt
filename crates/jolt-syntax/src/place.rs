// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for syntax trees of any language:
// - java/java-impl/src/com/intellij/codeInsight/template/JavaCodeContextType.java
// - python/python-code-insight/src/com/jetbrains/python/codeInsight/liveTemplates/PythonTemplateContextType.java
// - java/java-impl/src/com/intellij/codeInsight/template/macro/MacroUtil.java

//! What can be written at a place of the code, and what is declared there, as live templates want to know.

use ropey::Rope;
use tree_sitter::Node;

use crate::Syntax;
use crate::elements::{child, has_statements, is_call};
use crate::typing::{is_interpolation, literal};
use crate::unwrapping::{is_bare, is_comment, is_root, named};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    Comment,
    String,
    /// After a dot or the like.
    Member,
    Statement,
    Expression,
    /// Where members of a type, or what a file has outside of functions, are declared.
    Declaration,
    /// The text of a document, between its tags.
    Text,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodePlace {
    pub kind: PlaceKind,
    /// In no function or type.
    pub is_top_level: bool,
    pub in_class: bool,
    pub in_parameters: bool,
    /// The statement before it is an `if` that can have an `else`.
    pub after_if: bool,
}

/// The functions and types around a place, from the innermost.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Owners {
    pub class: Option<String>,
    pub function: Option<String>,
    pub parameters: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    /// The type as it is written.
    pub sort: Option<String>,
    /// The first value, as it is written, and whether it is a list or something else to go through.
    pub value: Option<String>,
    pub is_list: bool,
}

/// What a word is replaced by to learn what its place is: a statement in one language and an expression in any.
const PROBE: &str = "x";

fn ancestors(node: Node) -> impl Iterator<Item = Node> {
    std::iter::successors(Some(node), |node| node.parent())
}

pub(crate) fn is_class(node: Node) -> bool {
    node.is_named()
        && (["class", "interface", "struct", "enum", "record", "trait", "impl"].iter().any(|word| node.kind().starts_with(word))
            && ["declaration", "definition", "_item", "specifier"].iter().any(|word| node.kind().ends_with(word))
            || matches!(node.kind(), "class" | "module" if node.child_by_field_name("name").is_some()))
}

pub(crate) fn is_function(node: Node) -> bool {
    matches!(
        node.kind(),
        "method_declaration"
            | "constructor_declaration"
            | "compact_constructor_declaration"
            | "function_item"
            | "function_definition"
            | "function_declaration"
            | "generator_function_declaration"
            | "method_definition"
            | "local_function_statement"
            | "method"
            | "singleton_method"
    )
}

fn is_lambda(node: Node) -> bool {
    node.is_named() && (node.kind().contains("lambda") || matches!(node.kind(), "arrow_function" | "closure_expression" | "func_literal"))
}

/// The body of a type, or something else that has only declarations in it.
pub(crate) fn has_declarations(node: Node, language: &str) -> bool {
    let kind = node.kind();
    matches!(kind, "class_body" | "interface_body" | "enum_body" | "enum_body_declarations" | "declaration_list" | "annotation_type_body")
        || language == "cpp" && kind == "field_declaration_list"
        || is_root(node) && !is_script(language)
}

/// Whether statements can be at the top of a file.
fn is_script(language: &str) -> bool {
    matches!(language, "python" | "javascript" | "typescript" | "tsx" | "php" | "ruby" | "bash")
}

/// Whether a node is a statement by where it is.
fn is_statement(node: Node, language: &str) -> bool {
    let Some(parent) = node.parent() else { return false };
    let is_arm = parent.kind() == "switch_rule" || parent.kind() == "match_arm" && parent.child_by_field_name("value") == Some(node);
    let is_body = is_lambda(parent) && parent.child_by_field_name("body") == Some(node);
    has_statements(parent)
        || is_root(parent) && is_script(language)
        || matches!(parent.kind(), "do_group" | "global_statement" | "then" | "else" | "module" if is_script(language))
        || language == "bash" && node.kind() == "command"
        || is_bare(node)
        || is_arm
        || is_body
}

fn name(node: Node, rope: &Rope) -> Option<String> {
    let mut name = node.child_by_field_name("name").or_else(|| node.child_by_field_name("type"));
    // C has it in the declarator.
    let mut declarator = node.child_by_field_name("declarator");
    while let Some(inner) = declarator {
        name = Some(inner);
        declarator = inner.child_by_field_name("declarator");
    }
    name.map(|name| rope.byte_slice(name.byte_range()).to_string())
}

/// The character before a place, over blanks, and the one before that.
fn before(rope: &Rope, byte: usize) -> (char, char) {
    let mut chars = rope.chars_at(rope.byte_to_char(byte)).reversed().skip_while(|c| c.is_whitespace());
    (chars.next().unwrap_or(' '), chars.next().unwrap_or(' '))
}

pub(crate) fn is_name(node: Node) -> bool {
    node.child_count() == 0 && (node.kind().ends_with("identifier") || matches!(node.kind(), "name" | "word" | "constant"))
}

/// Whether a value is a list, or something else to go through.
fn is_list(value: Node, rope: &Rope) -> bool {
    let kind = value.kind();
    if ["array", "list", "tuple", "set", "dictionary", "slice"].iter().any(|word| kind.starts_with(word)) {
        return true;
    }
    if kind == "macro_invocation" || kind == "composite_literal" {
        let text = rope.byte_slice(value.byte_range()).to_string();
        return ["vec!", "[", "map["].iter().any(|start| text.starts_with(start));
    }
    is_call(value)
        && value.child_by_field_name("function").is_some_and(|function| {
            matches!(
                rope.byte_slice(function.byte_range()).to_string().as_str(),
                "list" | "tuple" | "set" | "dict" | "range" | "sorted" | "reversed" | "enumerate" | "zip" | "map" | "filter" | "open"
            )
        })
}

struct Scope<'a> {
    rope: &'a Rope,
    found: Vec<Variable>,
}

impl Scope<'_> {
    fn text(&self, node: Node) -> String {
        self.rope.byte_slice(node.byte_range()).to_string()
    }

    fn add(&mut self, name: Node, sort: Option<Node>, value: Option<Node>) {
        let name = match name.kind() {
            "mut_pattern"
            | "reference_pattern"
            | "pointer_declarator"
            | "typed_pattern"
            | "list_splat_pattern"
            | "dictionary_splat_pattern"
            | "variable_name" => name.named_child(name.named_child_count().saturating_sub(1) as u32).unwrap_or(name),
            _ => name,
        };
        // Several at once.
        if matches!(name.kind(), "expression_list" | "tuple_pattern" | "pattern_list" | "array_pattern" | "object_pattern") {
            named(name).into_iter().for_each(|name| self.add(name, None, None));
            return;
        }
        if !is_name(name) && name.kind() != "shorthand_property_identifier_pattern" && name.kind() != "self" {
            return;
        }
        let text = self.text(name);
        if text == "_" || text == "self" || self.found.iter().any(|known| known.name == text) {
            return;
        }
        self.found.push(Variable {
            name: text,
            sort: sort.map(|sort| self.text(sort).trim_start_matches([':', ' ']).to_owned()),
            is_list: value.is_some_and(|value| is_list(value, self.rope)),
            value: value.map(|value| self.text(value)),
        });
    }

    /// What a node declares for what is after it, or in it.
    fn declaration(&mut self, node: Node) {
        let field = |name| node.child_by_field_name(name);
        let sort = field("type");
        match node.kind() {
            "let_declaration" => {
                field("pattern").into_iter().for_each(|name| self.add(name, sort, field("value")));
            }
            "const_item" | "static_item" => field("name").into_iter().for_each(|name| self.add(name, sort, field("value"))),
            "short_var_declaration" => {
                let (names, values) = (field("left").map(named).unwrap_or_default(), field("right").map(named).unwrap_or_default());
                let is_even = names.len() == values.len();
                for (index, name) in names.into_iter().enumerate() {
                    self.add(name, None, values.get(index).copied().filter(|_| is_even));
                }
            }
            "assignment" | "assignment_expression" => {
                field("left").into_iter().for_each(|name| self.add(name, sort, field("right")));
            }
            "local_declaration_statement"
            | "expression_statement"
            | "var_declaration"
            | "export_statement"
            | "global_statement"
            | "const_declaration"
            | "decorated_definition" => named(node).into_iter().for_each(|node| self.declaration(node)),
            "var_spec" | "const_spec" => {
                let value = field("value").and_then(|values| values.named_child(0));
                field("name").into_iter().for_each(|name| self.add(name, sort, value));
            }
            "local_variable_declaration" | "lexical_declaration" | "variable_declaration" | "declaration" | "field_declaration" => {
                let mut cursor = node.walk();
                let parts: Vec<_> = node.children_by_field_name("declarator", &mut cursor).collect();
                let parts = if parts.is_empty() { named(node) } else { parts };
                for part in parts {
                    if part.kind().ends_with("declarator") {
                        let mut name = part.child_by_field_name("name").or_else(|| part.child_by_field_name("declarator")).unwrap_or(part);
                        while let Some(inner) = name.child_by_field_name("declarator") {
                            name = inner;
                        }
                        let last = part.named_child(part.named_child_count().saturating_sub(1) as u32);
                        let value = last.filter(|last| last.prev_sibling().is_some_and(|sign| sign.kind() == "="));
                        let sort = part.child_by_field_name("type").or(sort);
                        self.add(name, sort, part.child_by_field_name("value").or(value));
                    } else if is_name(part) && Some(part) != sort {
                        self.add(part, sort, None);
                    }
                }
            }
            _ => {}
        }
    }

    /// Parameters, in order.
    fn parameters(&mut self, list: Node) {
        if is_name(list) {
            return self.add(list, None, None);
        }
        for node in named(list) {
            let field = |name| node.child_by_field_name(name);
            if is_name(node) {
                self.add(node, None, None);
                continue;
            }
            let sort = field("type");
            let mut cursor = node.walk();
            let mut names: Vec<_> = node.children_by_field_name("name", &mut cursor).collect();
            if names.is_empty() {
                let varying = child(node, &["variable_declarator"]).and_then(|part| part.child_by_field_name("name"));
                names.extend(varying.or_else(|| field("pattern")).or_else(|| field("declarator")).or_else(|| node.named_child(0)));
            }
            names.into_iter().for_each(|name| self.add(name, sort, field("value")));
        }
    }

    /// What is declared at a place, the nearest first (`MacroUtil.getVariablesVisibleAt`).
    fn collect(&mut self, leaf: Node, at: usize) {
        for node in ancestors(leaf) {
            let is_type = node.kind().ends_with("body") || node.kind() == "declaration_list" || node.kind() == "enum_body_declarations";
            let is_type = is_type && node.parent().is_some_and(is_class) && !has_statements(node);
            let children = named(node);
            if is_type {
                children.into_iter().filter(|child| child.kind() == "field_declaration").for_each(|child| self.declaration(child));
            } else {
                let is_before = |child: &&Node| child.end_byte() <= at;
                children.iter().rev().filter(is_before).for_each(|child| self.declaration(*child));
            }
            let field = |name| node.child_by_field_name(name);
            let in_body = field("body").is_some_and(|body| body.start_byte() <= at);
            match node.kind() {
                _ if !in_body => {}
                "enhanced_for_statement" => field("name").into_iter().for_each(|name| self.add(name, field("type"), None)),
                "for_expression" => field("pattern").into_iter().for_each(|name| self.add(name, None, None)),
                "for_statement" if field("left").is_some() => field("left").into_iter().for_each(|name| self.add(name, None, None)),
                "for_in_statement" | "foreach_statement" => field("left").into_iter().for_each(|name| self.add(name, field("type"), None)),
                "for_statement" => {
                    for part in named(node).into_iter().filter(|part| Some(*part) != field("body")) {
                        self.declaration(part);
                        if part.kind() == "for_clause" {
                            part.child_by_field_name("initializer").into_iter().for_each(|part| self.declaration(part));
                        } else if part.kind() == "range_clause" {
                            let names = part.child_by_field_name("left").map(named).unwrap_or_default();
                            names.into_iter().for_each(|name| self.add(name, None, None));
                        }
                    }
                }
                _ if is_function(node) || is_lambda(node) => {
                    let mut around = field("declarator");
                    let mut list = field("parameters");
                    while let Some(declarator) = around.filter(|_| list.is_none()) {
                        list = declarator.child_by_field_name("parameters");
                        around = declarator.child_by_field_name("declarator");
                    }
                    list.or_else(|| field("parameter")).into_iter().for_each(|list| self.parameters(list));
                }
                _ => {}
            }
        }
    }
}

impl Syntax {
    /// What to write in place of the word at a place, for [`Self::place`] and [`Self::declared`] to look at.
    pub fn probe(&self, as_statement: bool) -> String {
        let ends = !matches!(
            self.language().name,
            "python" | "go" | "ruby" | "bash" | "html" | "xml" | "css" | "yaml" | "toml" | "markdown" | "json"
        );
        format!("{PROBE}{}", if as_statement && ends { ";" } else { "" })
    }

    /// What can be written where a probe is.
    pub fn place(&self, rope: &Rope, at: usize) -> Option<CodePlace> {
        let tree = self.tree()?;
        let language = self.language().name;
        let leaf = tree.root_node().descendant_for_byte_range(at, at + PROBE.len())?;
        let owners = || ancestors(leaf).skip(1);
        let is_literal = ancestors(leaf).take_while(|node| !is_interpolation(*node)).any(|node| literal(node).is_some());
        let in_text = matches!(leaf.kind(), "text" | "raw_text" | "CharData" | "CData")
            || is_root(leaf)
            || self.language().is_markup() && leaf.kind() == "ERROR";
        let first = |node: &Node| node.start_byte() == at;
        // The largest node that starts here and that isn't just a list of statements.
        let stated = ancestors(leaf).take_while(first).find(|node| node.kind() != "ERROR" && is_statement(*node, language));
        let sign = before(rope, at);
        let is_member = matches!(sign, ('.', other) if other != '.')
            || sign == (':', ':')
            || sign == ('>', '-') && matches!(language, "c" | "cpp" | "php");
        let line = rope.byte_slice(rope.line_to_byte(rope.byte_to_line(at))..at);
        let starts_line = line.chars().all(char::is_whitespace);
        let kind = if ancestors(leaf).any(is_comment) {
            PlaceKind::Comment
        } else if is_literal {
            PlaceKind::String
        } else if matches!(language, "html" | "xml" | "markdown") {
            if in_text { PlaceKind::Text } else { PlaceKind::Other }
        } else if is_member {
            PlaceKind::Member
        } else if stated.is_some() {
            PlaceKind::Statement
        } else if self.is_declaration(leaf, sign.0, starts_line) {
            PlaceKind::Declaration
        } else if self.is_expression(leaf, sign) {
            PlaceKind::Expression
        } else {
            PlaceKind::Other
        };
        let previous = stated.and_then(|node| {
            std::iter::successors(node.prev_named_sibling(), |node| node.prev_named_sibling()).find(|node| !is_comment(*node))
        });
        Some(CodePlace {
            kind,
            is_top_level: !owners().any(|node| is_class(node) || is_function(node) || is_lambda(node)),
            in_class: owners().any(is_class),
            in_parameters: owners().take_while(|node| !has_statements(*node)).any(|node| node.kind().ends_with("parameters")),
            after_if: previous.is_some_and(|node| {
                let mut last = if node.kind() == "expression_statement" { node.named_child(0).unwrap_or(node) } else { node };
                while let Some(other) = last.child_by_field_name("alternative") {
                    last = if other.kind() == "else_clause" { other.named_child(0).unwrap_or(other) } else { other };
                }
                matches!(last.kind(), "if_statement" | "if_expression")
            }),
        })
    }

    fn is_declaration(&self, leaf: Node, sign: char, starts_line: bool) -> bool {
        let around = ancestors(leaf).skip(1).find(|node| {
            node.kind() != "ERROR"
                && !matches!(
                    node.kind(),
                    "expression_statement"
                        | "field_declaration"
                        | "declaration"
                        | "type_identifier"
                        | "enum_constant"
                        | "public_field_definition"
                        | "property_signature"
                )
        });
        let begins = matches!(sign, '{' | '}' | ';' | ' ') || starts_line && !matches!(sign, '(' | ',' | '=' | '+' | '&' | '|');
        begins && around.is_some_and(|node| has_declarations(node, self.language().name))
    }

    fn is_expression(&self, leaf: Node, sign: (char, char)) -> bool {
        const NAMES: [&str; 11] =
            ["name", "property", "field", "type", "pattern", "declarator", "parameters", "parameter", "key", "label", "alias"];
        let Some(parent) = leaf.parent().filter(|_| is_name(leaf)) else { return false };
        let field =
            (0..parent.child_count()).find(|index| parent.child(*index) == Some(leaf)).and_then(|index| parent.field_name_for_child(index));
        let is_type = leaf.kind() == "type_identifier" || parent.kind().contains("parameter") || parent.kind().contains("type");
        let after_word = sign.0.is_alphanumeric() || matches!(sign.0, ')' | ']' | '"' | '\'' | '`' | '}');
        if parent.kind() == "ERROR" {
            // `return x`, but not `a x`.
            return !after_word;
        }
        !is_type && field.is_none_or(|field| !NAMES.contains(&field))
    }

    /// Where Java code in a range names classes, without a package or another class before them.
    pub fn java_class_names(&self, range: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
        let mut found = Vec::new();
        let Some(tree) = self.tree() else { return found };
        let mut cursor = tree.walk();
        let mut goes_in = true;
        loop {
            let node = cursor.node();
            let is_apart = node.end_byte() <= range.start || node.start_byte() >= range.end;
            if goes_in && !is_apart && range.start <= node.start_byte() && node.end_byte() <= range.end {
                let is_first = node.prev_named_sibling().is_none();
                let is_class = match (node.kind(), node.parent().map(|parent| parent.kind())) {
                    ("type_identifier", Some("scoped_type_identifier")) => is_first,
                    ("type_identifier", _) => true,
                    ("identifier", Some("method_invocation" | "field_access")) => cursor.field_name() == Some("object"),
                    ("identifier", Some("method_reference" | "marker_annotation" | "annotation")) => is_first,
                    _ => false,
                };
                found.extend(is_class.then(|| node.byte_range()));
            }
            if goes_in && !is_apart && cursor.goto_first_child() {
                continue;
            }
            goes_in = cursor.goto_next_sibling();
            if !goes_in && !cursor.goto_parent() {
                return found;
            }
        }
    }

    /// The functions and types around a place.
    pub fn owners(&self, rope: &Rope, at: usize) -> Owners {
        let mut found = Owners::default();
        let Some(leaf) = self.tree().and_then(|tree| tree.root_node().descendant_for_byte_range(at, at)) else { return found };
        for node in ancestors(leaf) {
            if found.function.is_none() && found.class.is_none() && is_function(node) {
                found.function = name(node, rope);
                let mut scope = Scope { rope, found: Vec::new() };
                let list = node
                    .child_by_field_name("parameters")
                    .or_else(|| node.child_by_field_name("declarator")?.child_by_field_name("parameters"));
                list.into_iter().for_each(|list| scope.parameters(list));
                found.parameters = scope.found.into_iter().map(|declared| declared.name).collect();
                // Go names the type before the method.
                let receiver = node.child_by_field_name("receiver").and_then(|list| list.named_child(0));
                let receiver = receiver.and_then(|parameter| parameter.child_by_field_name("type"));
                found.class = receiver.map(|sort| rope.byte_slice(sort.byte_range()).to_string().trim_start_matches('*').to_owned());
            } else if found.class.is_none() && is_class(node) {
                found.class = name(node, rope);
            }
        }
        found
    }

    /// The variables that can be used at a place, the nearest first.
    pub fn declared(&self, rope: &Rope, at: usize) -> Vec<Variable> {
        let mut scope = Scope { rope, found: Vec::new() };
        if let Some(leaf) = self.tree().and_then(|tree| tree.root_node().descendant_for_byte_range(at, at)) {
            // A place between two nodes belongs to what is around both.
            let around = ancestors(leaf).find(|node| node.start_byte() <= at && (at < node.end_byte() || node.parent().is_none()));
            around.into_iter().for_each(|leaf| scope.collect(leaf, at));
        }
        scope.found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Language;

    fn parsed(name: &str, text: &str) -> (Syntax, Rope) {
        let rope = Rope::from_str(text);
        let syntax = Syntax::new(Language::for_path(std::path::Path::new(name)).unwrap());
        syntax.parse(&rope, None);
        (syntax, rope)
    }

    /// The kinds of the places at each `|`, looked at one at a time.
    fn kinds(name: &str, text: &str) -> Vec<PlaceKind> {
        places(name, text).into_iter().map(|place| place.kind).collect()
    }

    fn places(name: &str, text: &str) -> Vec<CodePlace> {
        let places: Vec<usize> = text.match_indices('|').enumerate().map(|(index, (at, _))| at - index).collect();
        let bare = text.replace('|', "");
        let probed = |at: usize, as_statement| {
            let (syntax, _) = parsed(name, "");
            let probed = format!("{}{}{}", &bare[..at], syntax.probe(as_statement), &bare[at..]);
            let (syntax, rope) = parsed(name, &probed);
            syntax.place(&rope, at).unwrap()
        };
        places
            .into_iter()
            .map(|at| {
                let place = probed(at, true);
                if matches!(place.kind, PlaceKind::Statement | PlaceKind::Declaration) { place } else { probed(at, false) }
            })
            .collect()
    }

    use PlaceKind::*;

    #[test]
    fn java() {
        let text = "|\nclass A {\n    |\n    int a = |;\n    void f(int b|) {\n        |\n        if (|) |;\n        g(1, |);\n        a.|;\n        \
                    String s = \"|\";\n        // |\n        run(() -> |);\n        return |;\n    }\n    |\n    void g() {}\n}\n";
        let expected = [
            Declaration,
            Declaration,
            Expression,
            Other,
            Statement,
            Expression,
            Statement,
            Expression,
            Member,
            String,
            Comment,
            Statement,
            Expression,
            Declaration,
        ];
        assert_eq!(kinds("A.java", text), expected);
        let after = places("A.java", "class A { void f() { if (a) { } | if (a) {} else {} | if (a) {} else if (b) {} | } }");
        assert_eq!(after.iter().map(|place| place.after_if).collect::<Vec<_>>(), [true, false, true]);
    }

    #[test]
    fn other_languages() {
        let text =
            "|\nfn f(a: |) {\n    |\n    let b = |;\n    match b {\n        1 => |,\n    }\n    b.|c;\n    |\n}\nimpl A {\n    |\n}\n";
        assert_eq!(kinds("a.rs", text), [Declaration, Other, Statement, Expression, Statement, Member, Statement, Declaration]);
        let text = "package a\n\n|\n\nfunc f() {\n\t|\n\tb := |\n\tfor {\n\t\t|\n\t}\n\tg(|)\n}\n";
        assert_eq!(kinds("a.go", text), [Declaration, Statement, Expression, Statement, Expression]);
        let text = "|\nclass A:\n    |\n    def f(self, |):\n        |\n        x = |\n        x.|\n        '|'\n";
        assert_eq!(kinds("a.py", text), [Statement, Statement, Other, Statement, Expression, Member, String]);
        let places = places("a.py", "|\nclass A:\n    |\n    def f(self, |):\n        |\n");
        let facts: Vec<_> = places.iter().map(|place| (place.is_top_level, place.in_class, place.in_parameters)).collect();
        assert_eq!(facts, [(true, false, false), (false, true, false), (false, true, true), (false, true, false)]);
        assert_eq!(kinds("a.ts", "|\nconst a = |;\nfunction f() { | }\nclass A { | }\n"), [Statement, Expression, Statement, Declaration]);
        assert_eq!(kinds("a.c", "|\nint main() {\n    |\n    int a = |;\n}\n"), [Declaration, Statement, Expression]);
        assert_eq!(kinds("a.sh", "|\nif a; then\n    |\nfi\n"), [Statement, Statement]);
        assert_eq!(kinds("a.html", "<body>\n|\n<p>a |</p><a href='|'></a>\n</body>"), [Text, Text, String]);
    }

    fn names(name: &str, text: &str) -> std::string::String {
        let at = text.find('|').unwrap();
        let (syntax, rope) = parsed(name, &text.replace('|', "x"));
        let show = |declared: Variable| {
            let sort = declared.sort.map(|sort| format!(": {sort}")).unwrap_or_default();
            format!("{}{sort}{}", declared.name, if declared.is_list { " *" } else { "" })
        };
        syntax.declared(&rope, at).into_iter().map(show).collect::<Vec<_>>().join(", ")
    }

    #[test]
    fn what_is_declared() {
        let text = "class A {\n    int a;\n    void f(String b, int[] c) {\n        { int no; }\n        var d = 1, e = 2;\n        \
                    for (int i = 0; i < 1; i++) {\n            for (String s : c) {\n                |;\n                int no;\n            }\n        }\n    }\n}\n";
        assert_eq!(names("A.java", text), "s: String, i: int, d: var, e: var, b: String, c: int[], a: int");
        let text = "fn f(a: &[u8], mut b: String) {\n    let c: Vec<u8> = Vec::new();\n    let mut d = vec![1];\n    for e in d {\n        |;\n    }\n}\n";
        assert_eq!(names("a.rs", text), "e, d *, c: Vec<u8>, a: &[u8], b: String");
        let text = "package a\nvar z []int\nfunc (r *T) f(a, b int, c []string) {\n\td, err := g()\n\te := []int{1}\n\tfor i, v := range e {\n\t\t|\n\t}\n}\n";
        assert_eq!(names("a.go", text), "i, v, e *, d, err, a: int, b: int, c: []string, z: []int");
        let text = "g = 1\ndef f(self, a, b: list[int], c=()):\n    d = [1]\n    for e in d:\n        |\n";
        assert_eq!(names("a.py", text), "e, d *, a, b: list[int], c *, g");
        let text = "const a = [1], b = 2;\nfunction f(c: string[], d) {\n    for (const e of a) {\n        |;\n    }\n}\n";
        assert_eq!(names("a.ts", text), "e, c: string[], d, a *, b");
    }

    #[test]
    fn what_is_around() {
        let owners = |name: &str, text: &str| {
            let (syntax, rope) = parsed(name, &text.replace('|', "x"));
            let found = syntax.owners(&rope, text.find('|').unwrap());
            format!("{} {} ({})", found.class.unwrap_or_default(), found.function.unwrap_or_default(), found.parameters.join(", "))
        };
        assert_eq!(owners("A.java", "class A { void f(int a, String... b) { |; } }"), "A f (a, b)");
        assert_eq!(owners("a.rs", "impl B for A { fn f(&self, a: u8) { |; } }"), "A f (a)");
        assert_eq!(owners("a.go", "package a\nfunc (r *T) f(a, b int) {\n\t|\n}\n"), "T f (a, b)");
        assert_eq!(owners("a.py", "class A:\n    def f(self, a):\n        |\n"), "A f (a)");
    }
}
