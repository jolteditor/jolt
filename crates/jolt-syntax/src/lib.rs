//! Syntax trees and highlighting with tree-sitter, in place of IntelliJ's lexers, PSI and TextMate
//! grammars (a deliberate difference: see `docs/architecture.md`). The colors are still the editor
//! color scheme's, by IntelliJ's keys.

mod addresses;
mod backdrops;
mod commands;
mod constructs;
mod crumbs;
mod elements;
mod folding;
mod indents;
mod json;
mod keys;
mod known_keys;
mod laid_over;
mod language;
mod markup;
mod moving;
mod names;
mod paths;
mod place;
mod postfix;
mod scopes;
mod separators;
mod surrounding;
mod tag_pairs;
mod tags;
mod typing;
mod unwrapping;

use std::collections::HashMap;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ropey::Rope;
use tree_sitter::{InputEdit, Node, ParseOptions, Parser, Point, QueryCursor, StreamingIterator as _, Tree};

pub use addresses::Addresses;
pub use backdrops::Backdrop;
pub use commands::Subject;
pub use crumbs::{Crumb, CrumbPart, json_name, json_pointer, yaml_name};
pub use elements::{Element, ElementKind};
pub use folding::{Fold, FoldKind};
pub use indents::{Depth, LineIndent};
pub use known_keys::known_keys;
pub use laid_over::laid_over;
use language::CaptureKeys;

pub use keys::{Keys, is_comment, is_more_telling, is_string, of_language};
pub use language::{Language, XML_EXTENSIONS};
pub use moving::{Between, Indent, Moved, Movement, element_movement};
pub use paths::{PathFiles, PathKind, PathPlace, SHELL_SPECIAL};
pub use place::{CodePlace, Owners, PlaceKind, Variable};
pub use postfix::{Candidate, Creates};
pub use scopes::Scope;
pub use surrounding::{Declared, Expression, Place, Sort, Statements, Surroundable, Values};
pub use tag_pairs::{TagBracket, TagPair};
pub use tags::{TagPart, Tags};
pub use typing::{Literal, Typing};
pub use unwrapping::{Part, Unwrapping};

/// Embedded texts in embedded texts are followed this deep (Markdown, its HTML, its scripts).
const MAX_DEPTH: usize = 3;
/// A longer embedded text stays plain: it is parsed while painting.
const EMBEDDED_LIMIT: usize = 256 * 1024;

/// A text's syntax tree. Clones are for the same text and share the tree, whichever of them
/// parses it.
#[derive(Clone)]
pub struct Syntax {
    language: &'static Language,
    parsed: Arc<OnceLock<Parsed>>,
    /// The tree from before the last edits, moved along with them: the next parse reuses it, and
    /// until then it still gives nearly right colors.
    old: Option<Tree>,
    id: u64,
}

struct Parsed {
    tree: Tree,
    /// The trees of the embedded texts painted so far, by language and range.
    embedded: Mutex<HashMap<(&'static str, usize, usize), Option<Tree>>>,
    /// The tags of XML that has errors, once something asked for them.
    tags: OnceLock<Option<Tags>>,
}

/// Bytes of the text and the color scheme keys for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub keys: Keys,
    /// Those of what it is in, the nearest first, whose attributes show where its own set none (`LayeredTextAttributes`).
    pub outer: Vec<Keys>,
}

impl Span {
    pub fn new(range: Range<usize>, keys: Keys) -> Self {
        Self { range, keys, outer: Vec::new() }
    }
}

/// What the captures set for some bytes. A byte has the index of its layer, whose first one sets nothing.
struct Painted {
    /// Each with the layer that shows where it sets none, and whether it shows where those in it set none.
    layers: Vec<(Keys, usize, bool)>,
    bytes: Vec<usize>,
}

impl Painted {
    fn new(len: usize) -> Self {
        Self { layers: vec![(&[], 0, false)], bytes: vec![0; len] }
    }

    fn fill(&mut self, bytes: Range<usize>, CaptureKeys { keys, is_layered, is_ground, is_bare }: CaptureKeys) {
        let mut last = None;
        for byte in &mut self.bytes[bytes] {
            let ground = || {
                std::iter::successors(Some(*byte), |layer| Some(self.layers[*layer].1)).find(|layer| *layer == 0 || self.layers[*layer].2)
            };
            let under = if is_layered {
                *byte
            } else if is_bare {
                0
            } else {
                ground().unwrap_or(0)
            };
            if last != Some(under) {
                last = Some(under);
                self.layers.push((keys, under, is_ground));
            }
            *byte = self.layers.len() - 1;
        }
    }

    fn is_same(&self, a: usize, b: usize) -> bool {
        let ((keys, under, _), (other, other_under, _)) = (self.layers[a], self.layers[b]);
        a == b || a != 0 && b != 0 && std::ptr::eq(keys, other) && self.is_same(under, other_under)
    }

    /// The spans of the bytes, of which the first is at `start`.
    fn spans(&self, start: usize) -> Vec<Span> {
        let mut spans = Vec::new();
        let mut at = 0;
        for same in self.bytes.chunk_by(|a, b| self.is_same(*a, *b)) {
            let range = start + at..start + at + same.len();
            at += same.len();
            if same[0] != 0 {
                let (keys, under, _) = self.layers[same[0]];
                let outer = std::iter::successors(Some(under), |layer| Some(self.layers[*layer].1)).take_while(|layer| *layer != 0);
                spans.push(Span { range, keys, outer: outer.map(|layer| self.layers[layer].0).collect() });
            }
        }
        spans
    }
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn point(rope: &Rope, byte: usize) -> Point {
    let row = rope.byte_to_line(byte);
    Point::new(row, byte - rope.line_to_byte(row))
}

fn parse(language: &tree_sitter::Language, rope: &Rope, old: Option<&Tree>, range: Option<Node>, budget: Option<Duration>) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(language).ok()?;
    if let Some(node) = range {
        parser.set_included_ranges(&[node.range()]).ok()?;
    }
    let until = budget.map(|budget| Instant::now() + budget);
    let mut out_of_time = |_: &tree_sitter::ParseState| match until {
        Some(until) if Instant::now() >= until => ControlFlow::Break(()),
        _ => ControlFlow::Continue(()),
    };
    let mut read = |byte: usize, _: Point| {
        if byte >= rope.len_bytes() {
            return &[][..];
        }
        let (chunk, start, ..) = rope.chunk_at_byte(byte);
        &chunk.as_bytes()[byte - start..]
    };
    parser.parse_with_options(&mut read, old, Some(ParseOptions::new().progress_callback(&mut out_of_time)))
}

impl Syntax {
    pub fn new(language: &'static Language) -> Self {
        Self { language, parsed: Arc::default(), old: None, id: next_id() }
    }

    pub fn language(&self) -> &'static Language {
        self.language
    }

    /// Changes with the text, and once the text is parsed.
    pub fn version(&self) -> (u64, bool) {
        (self.id, self.is_parsed())
    }

    pub fn is_parsed(&self) -> bool {
        self.parsed.get().is_some()
    }

    /// Parses `rope`, this syntax's text, unless a clone already has. Gives up after `budget`;
    /// returns whether there is a tree now.
    pub fn parse(&self, rope: &Rope, budget: Option<Duration>) -> bool {
        if self.is_parsed() {
            return true;
        }
        if budget.is_some() && !self.language.is_ready() {
            return false;
        }
        let Some(tree) = self.language.config().and_then(|config| parse(&config.language, rope, self.old.as_ref(), None, budget)) else {
            return false;
        };
        // Another clone may have been faster, with the same tree.
        self.parsed.set(Parsed { tree, embedded: Mutex::default(), tags: OnceLock::new() }).ok();
        true
    }

    /// Follows the replacement of the bytes `range` with `inserted`, about to be made in `rope`.
    pub fn edit(&mut self, rope: &Rope, range: Range<usize>, inserted: &str) {
        let mut old = self.parsed.get().map(|parsed| parsed.tree.clone()).or(self.old.take());
        if let Some(tree) = &mut old {
            let start_position = point(rope, range.start);
            let breaks = inserted.matches('\n').count();
            let new_end_position = match inserted.rfind('\n') {
                Some(last) => Point::new(start_position.row + breaks, inserted.len() - last - 1),
                None => Point::new(start_position.row, start_position.column + inserted.len()),
            };
            tree.edit(&InputEdit {
                start_byte: range.start,
                old_end_byte: range.end,
                new_end_byte: range.start + inserted.len(),
                start_position,
                old_end_position: point(rope, range.end),
                new_end_position,
            });
        }
        *self = Self { language: self.language, parsed: Arc::default(), old, id: next_id() };
    }

    /// The text's tree, or the one from before the last edits.
    fn tree(&self) -> Option<&Tree> {
        self.parsed.get().map(|parsed| &parsed.tree).or(self.old.as_ref())
    }

    /// The highlighted parts of the bytes `range`, in order and without overlaps.
    pub fn highlights(&self, rope: &Rope, range: Range<usize>) -> Vec<Span> {
        let parsed = self.parsed.get();
        let Some(tree) = self.tree() else { return Vec::new() };
        let range = range.start..range.end.min(rope.len_bytes());
        if range.is_empty() {
            return Vec::new();
        }
        let mut painted = Painted::new(range.len());
        paint(self.language, tree, rope, &range, &mut painted, parsed, 0);
        painted.spans(range.start)
    }
}

/// `range` without `sides` bytes at either side; empty if it's shorter, as a token of a tree from before the last edits can be.
fn inside(range: &Range<usize>, sides: usize) -> Range<usize> {
    let start = range.start + sides;
    start..range.end.saturating_sub(sides).max(start)
}

/// Sets the keys of `tree`'s captures in `painted`, the bytes `range`: an inner node's over an
/// outer one's, and for the same node a later rule's over an earlier one's.
fn paint(
    language: &'static Language,
    tree: &Tree,
    rope: &Rope,
    range: &Range<usize>,
    painted: &mut Painted,
    parsed: Option<&Parsed>,
    depth: usize,
) {
    let Some(config) = language.config() else { return };
    // A tree from before the last edits can cut into the characters written since.
    let whole = |at: usize| if parsed.is_none() { rope.char_to_byte(rope.byte_to_char(at)) } else { at };
    let mut fill = |node: Range<usize>, keys: CaptureKeys| {
        let start = whole(node.start.clamp(range.start, range.end)) - range.start;
        let end = whole(node.end.clamp(range.start, range.end)) - range.start;
        painted.fill(start..end.max(start), keys);
    };
    if language.name == "json" {
        for (token, capture) in json::tokens(rope, tree, range) {
            let Some(keys) = keys::keys(language.name, capture) else { continue };
            fill(token, CaptureKeys::plain(keys));
        }
        return;
    }
    let text = |node: Node| rope.get_byte_slice(node.byte_range()).into_iter().flat_map(|slice| slice.chunks()).map(str::as_bytes);
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(range.clone());
    let mut found = Vec::new();
    let mut matches = cursor.matches(&config.highlights, tree.root_node(), text);
    while let Some(found_match) = matches.next() {
        for capture in found_match.captures() {
            let is_tag = config.highlights.capture_names()[capture.index as usize] == "tag.whole";
            if let Some(parts) = is_tag.then(|| markup::on_tag(rope, capture.node, range)).flatten() {
                let parts = parts.into_iter().filter_map(|(part, name)| Some((part, CaptureKeys::of(language.name, name)?)));
                found.extend(parts.map(|(part, keys)| (part, found_match.pattern_index, keys)));
                continue;
            }
            if let Some(of_capture) = config.keys[capture.index as usize] {
                let shown = range;
                let mut range = capture.node.byte_range();
                // Markdown's `<address>`: the brackets aren't part of the token (`MarkdownTokenTypes.AUTOLINK`).
                if matches!(capture.node.kind(), "uri_autolink" | "email_autolink") {
                    range = inside(&range, 1);
                }
                // The grammar leaves out the white space it starts with.
                if capture.node.kind() == "heredoc_body" {
                    range.start = rope.line_to_byte(rope.byte_to_line(range.start));
                }
                // Of an escape that Python or TOML doesn't have, the grammar tells only the first character.
                if matches!(capture.node.kind(), "\\" | "ERROR") {
                    range.end = rope.char_to_byte((rope.byte_to_char(range.end) + 1).min(rope.len_chars()));
                }
                // The grammar has `$(` and the like in one, and in strings the white space before them in it too.
                if language.name == "bash" && capture.node.kind().starts_with('$') {
                    range.start = range.end.saturating_sub(capture.node.kind().len());
                }
                if language.name == "bash" && matches!(capture.node.kind(), "${" | "$(" | "$((") {
                    let dollar = range.start..range.start + 1;
                    found.push((dollar, found_match.pattern_index, CaptureKeys::plain(keys::SHELL_KEYWORD)));
                }
                // `MarkdownTokenTypes.CODE_LINE`: the line breaks aren't part of the tokens.
                let lines = if capture.node.kind() == "indented_code_block" { lines(rope, &range, shown) } else { vec![range] };
                found.extend(lines.into_iter().map(|range| (range, found_match.pattern_index, of_capture)));
                if language.name == "bash" && is_argument_of_let(rope, capture.node) {
                    let inside = inside(&capture.node.byte_range(), 1);
                    let numbers = numbers(rope, inside.clone());
                    found.push((inside, found_match.pattern_index, CaptureKeys::plain(&[])));
                    found.extend(numbers.map(|number| (number, found_match.pattern_index, CaptureKeys::plain(keys::SHELL_NUMBER))));
                }
                // `XmlNsPrefixAnnotator`.
                if let Some(prefix) = markup::prefix(rope, capture.node) {
                    found.push((prefix, found_match.pattern_index, CaptureKeys::plain(&["XML_NS_PREFIX", "DEFAULT_INSTANCE_FIELD"])));
                }
                for entity in markup::entities_in_value(rope, capture.node) {
                    found.extend(CaptureKeys::of(language.name, "entity").map(|keys| (entity, found_match.pattern_index, keys)));
                }
            }
        }
    }
    found.sort_by_key(|(node, pattern, _)| (node.start, std::cmp::Reverse(node.end), *pattern));
    for (i, (node, _, keys)) in found.iter().enumerate() {
        // Of several for the same bytes the last one goes, over those that show under others.
        if keys.is_ground || found.get(i + 1).is_none_or(|(next, ..)| next != node) {
            fill(node.clone(), *keys);
        }
    }

    let Some(parsed) = parsed.filter(|_| depth < MAX_DEPTH) else { return };
    for (embedded, tree) in embedded_trees(config, tree, rope, range, parsed) {
        paint(embedded, &tree, rope, range, painted, Some(parsed), depth + 1);
    }
}

/// Whether a shell's text is an expression: `let "a = 1"`.
fn is_argument_of_let(rope: &Rope, node: Node) -> bool {
    let name = |command: Node| command.child_by_field_name("name").is_some_and(|name| rope.byte_slice(name.byte_range()) == "let");
    node.kind() == "string" && node.byte_range().len() > 2 && node.parent().is_some_and(name)
}

/// The numbers among the words in the bytes `range`.
fn numbers(rope: &Rope, range: Range<usize>) -> impl Iterator<Item = Range<usize>> {
    let text = rope.byte_slice(range.clone()).to_string();
    let word = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_' || !byte.is_ascii();
    let mut at = range.start;
    let mut found = Vec::new();
    for part in text.as_bytes().chunk_by(|a, b| word(a) == word(b)) {
        if part[0].is_ascii_digit() {
            found.push(at..at + part.len());
        }
        at += part.len();
    }
    found.into_iter()
}

/// The text of each line of the bytes `range`, as far as it is in `shown`.
fn lines(rope: &Rope, range: &Range<usize>, shown: &Range<usize>) -> Vec<Range<usize>> {
    let (start, end) = (range.start.max(shown.start), range.end.min(shown.end));
    let of_line = |line: usize| {
        let text = rope.line(line);
        let breaks = text.chars_at(text.len_chars()).reversed().take_while(|char| matches!(char, '\r' | '\n')).count();
        let from = rope.line_to_byte(line);
        from.max(start)..(from + text.len_bytes() - breaks).min(end)
    };
    let lines = rope.byte_to_line(start)..=rope.byte_to_line(end.max(start));
    lines.map(of_line).filter(|line| line.start < line.end).collect()
}

/// The texts in other languages in the bytes `range`, parsed once.
fn embedded_trees(
    config: &language::Config,
    tree: &Tree,
    rope: &Rope,
    range: &Range<usize>,
    parsed: &Parsed,
) -> Vec<(&'static Language, Tree)> {
    let Some(query) = &config.injections else { return Vec::new() };
    let text = |node: Node| rope.get_byte_slice(node.byte_range()).into_iter().flat_map(|slice| slice.chunks()).map(str::as_bytes);
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(range.clone());
    let mut trees = Vec::new();
    let content = query.capture_index_for_name("injection.content");
    let named = query.capture_index_for_name("injection.language");
    let mut matches = cursor.matches(query, tree.root_node(), text);
    while let Some(found) = matches.next() {
        let set = query.property_settings(found.pattern_index).iter().find(|property| &*property.key == "injection.language");
        let name = set.and_then(|property| property.value.as_deref().map(str::to_owned)).or_else(|| {
            let node = found.captures().iter().find(|capture| Some(capture.index) == named)?.node;
            Some(rope.get_byte_slice(node.byte_range())?.to_string())
        });
        let Some(embedded) = name.as_deref().and_then(Language::named) else { continue };
        for capture in found.captures().iter().filter(|capture| Some(capture.index) == content) {
            let node = capture.node;
            if node.byte_range().len() > EMBEDDED_LIMIT {
                continue;
            }
            let key = (embedded.name, node.start_byte(), node.end_byte());
            let known = parsed.embedded.lock().unwrap_or_else(PoisonError::into_inner).get(&key).cloned();
            let tree = known.unwrap_or_else(|| {
                let tree = embedded.config().and_then(|config| parse(&config.language, rope, None, Some(node), None));
                parsed.embedded.lock().unwrap_or_else(PoisonError::into_inner).insert(key, tree.clone());
                tree
            });
            trees.extend(tree.map(|tree| (embedded, tree)));
        }
    }
    trees
}

/// The children of a node that touch some bytes. It can have any number of others, such as a long list's items.
fn children_in<'a>(node: Node<'a>, range: &Range<usize>) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    let mut has_more = cursor.goto_first_child_for_byte(range.start).is_some();
    let mut found = Vec::new();
    while has_more && cursor.node().start_byte() < range.end {
        if range.start < cursor.node().end_byte() {
            found.push(cursor.node());
        }
        has_more = cursor.goto_next_sibling();
    }
    found
}

/// Calls `show` with the text's tree, once it is parsed, and those of the texts in it.
fn for_each_tree(syntax: &Syntax, rope: &Rope, show: impl FnMut(&'static str, &Tree)) {
    for_each_tree_in(syntax, rope, &(0..rope.len_bytes()), show);
}

/// The same with the trees of those texts in it that touch `range`.
fn for_each_tree_in(syntax: &Syntax, rope: &Rope, range: &Range<usize>, mut show: impl FnMut(&'static str, &Tree)) {
    let Some(parsed) = syntax.parsed.get() else { return };
    let mut open = vec![(syntax.language, parsed.tree.clone(), 0)];
    while let Some((language, tree, depth)) = open.pop() {
        show(language.name, &tree);
        if depth < MAX_DEPTH
            && let Some(config) = language.config()
        {
            open.extend(embedded_trees(config, &tree, rope, range, parsed).into_iter().map(|(language, tree)| (language, tree, depth + 1)));
        }
    }
}

#[cfg(test)]
mod random_text;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn syntax(file: &str, text: &str) -> (Syntax, Rope) {
        let syntax = Syntax::new(Language::for_path(Path::new(file)).unwrap());
        let rope = Rope::from_str(text);
        assert!(syntax.parse(&rope, None));
        (syntax, rope)
    }

    /// Each highlighted text with its first key.
    fn shown(syntax: &Syntax, rope: &Rope) -> Vec<(String, &'static str)> {
        let spans = syntax.highlights(rope, 0..rope.len_bytes());
        spans.into_iter().map(|span| (rope.byte_slice(span.range).to_string(), span.keys.first().copied().unwrap_or(""))).collect()
    }

    fn check(file: &str, text: &str, expected: &[(&str, &str)]) {
        let (syntax, rope) = syntax(file, text);
        let shown = shown(&syntax, &rope);
        for (text, key) in expected {
            assert!(shown.iter().any(|(t, k)| t == text && k == key), "{file}: no {text:?} as {key} in {shown:?}");
        }
    }

    #[test]
    fn rust() {
        check(
            "a.rs",
            "// é note\n/// Doc\n#[derive(Debug)]\nfn main() { let x = 1; run(\"a\\n\", true, MAX_LEN); self.field; println!(\"x\") }",
            &[
                ("// é note", "DEFAULT_LINE_COMMENT"),
                ("fn", "DEFAULT_KEYWORD"),
                ("main", "DEFAULT_FUNCTION_DECLARATION"),
                ("let", "DEFAULT_KEYWORD"),
                ("1", "DEFAULT_NUMBER"),
                ("run", "DEFAULT_FUNCTION_CALL"),
                ("\\n", "DEFAULT_VALID_STRING_ESCAPE"),
                ("true", "DEFAULT_KEYWORD"),
                ("MAX_LEN", "DEFAULT_CONSTANT"),
                ("field", "DEFAULT_INSTANCE_FIELD"),
                ("#[derive", "DEFAULT_METADATA"),
            ],
        );
    }

    #[test]
    fn other_languages() {
        let (declared, keyword, call) = ("DEFAULT_FUNCTION_DECLARATION", "DEFAULT_KEYWORD", "DEFAULT_FUNCTION_CALL");
        check("a.c", "int main(void) { return f(0); }", &[("int", keyword), ("main", declared), ("f", call)]);
        check("a.cpp", "void A::run() { auto p = nullptr; }", &[("run", declared), ("nullptr", keyword)]);
        check(
            "a.py",
            "@cache\ndef run(a):\n    return go(None)",
            &[("@cache", "PY.DECORATOR"), ("run", "PY.FUNC_DEFINITION"), ("go", "PY.FUNCTION_CALL")],
        );
        check("a.js", "function run() { return go(null) }", &[("run", declared), ("go", call), ("null", keyword)]);
        check("a.tsx", "const a: string = <b>{go()}</b>", &[("string", keyword), ("go", call)]);
        check("a.go", "func run() { go2(nil) }", &[("run", declared), ("go2", call), ("nil", keyword)]);
        check("a.java", "class A { int b; void run() { go(); } }", &[("int", keyword), ("run", declared), ("go", call)]);
        check("a.json", r#"{"a": "b", "c": 1}"#, &[(r#""a""#, "JSON.PROPERTY_KEY"), (r#""b""#, "JSON.STRING")]);
        check(
            "a.toml",
            "[a.b]\nc = \"d\\n\" # e\nf = [true, 2020-01-01]\n'g' = 1",
            &[
                ("a", "org.toml.KEY"),
                ("c", "org.toml.KEY"),
                ("\"d", "org.toml.STRING"),
                ("\\n", "org.toml.VALID_STRING_ESCAPE"),
                ("true", "org.toml.BOOLEAN"),
                ("2020-01-01", "org.toml.DATE"),
                ("'g'", "org.toml.KEY"),
            ],
        );
        check("a.yml", "a: b # c", &[("a", "YAML_SCALAR_KEY"), ("b", "YAML_TEXT"), ("# c", "YAML_COMMENT")]);
        check(
            "a.sh",
            "#!/bin/sh\n# c\nrun() { go -l > x; }\na=\"b ${c} $(d)\" && [ $a == 1 ]\nlet \"e = 2\"",
            &[
                ("#!/bin/sh", "BASH.SHEBANG"),
                ("# c", "BASH.LINE_COMMENT"),
                ("run", "BASH.FUNCTION_DEF_NAME"),
                ("go", "BASH.EXTERNAL_COMMAND"),
                (">", "BASH.REDIRECTION"),
                ("a", "BASH.VAR_DEF"),
                ("\"b ", "BASH.STRING"),
                ("$", "BASH.KEYWORD"),
                ("{", "BASH.BRACE"),
                ("c", "BASH.VAR_USE_COMPOSED"),
                ("(", "BASH.SUBSHELL_COMMAND"),
                ("&&", "BASH.CONDITIONAL"),
                ("$a", "BASH.VAR_USE"),
                ("1", "BASH.NUMBER"),
                ("2", "BASH.NUMBER"),
            ],
        );
        check("a.rb", "def run\nend", &[("def", keyword), ("run", declared)]);
        check("a.php", "<?php function run() {}", &[("run", declared)]);
        check(
            "a.xml",
            "<?xml version=\"1.0\"?>\n<!-- c -->\n<x:a b=\"&lt;c\">d</x:a>",
            &[("x", "XML_NS_PREFIX"), (":a", "XML_TAG_NAME"), ("b", "XML_ATTRIBUTE_NAME"), ("&lt;", "XML_ENTITY_REFERENCE")][1..],
        );
        let unfinished = "<a xmlns:b=\"c\">\n    <d\n</a>";
        check("a.xml", unfinished, &[("xmlns:", "XML_ATTRIBUTE_NAME"), ("b", "XML_NS_PREFIX"), ("d", "XML_TAG_NAME")]);
        check("a.cs", "class A { int Run() { return 1; } }", &[("int", keyword), ("Run", declared)]);
    }

    #[test]
    fn embedded_languages() {
        check(
            "a.html",
            "<p id=\"a\"><script>let x = 1</script><style>a { b: 2px }</style>",
            &[("p", "HTML_TAG_NAME"), ("let", "DEFAULT_KEYWORD"), ("b", "DEFAULT_INSTANCE_FIELD")],
        );
        check(
            "a.html",
            "<!DOCTYPE html><p id=\"a &quot; & b\">&lt;</p>",
            &[
                ("<!DOCTYPE", "HTML_TAG"),
                ("=\"a ", "HTML_ATTRIBUTE_VALUE"),
                ("&quot;", "HTML_ENTITY_REFERENCE"),
                (" & b\"", "HTML_ATTRIBUTE_VALUE"),
                ("&lt;", "HTML_ENTITY_REFERENCE"),
            ],
        );
        check(
            "a.md",
            "# Title\n\nSome *text* and `code`.\n\n```rust\nfn run() {}\n```\n",
            &[("*", "MARKDOWN_ITALIC_MARKER"), ("text", "MARKDOWN_ITALIC"), ("code", "MARKDOWN_CODE_SPAN"), ("fn", "DEFAULT_KEYWORD")],
        );
    }

    /// The text on a tag's background, a line for each run.
    fn on_tags(name: &str, text: &str) -> Vec<String> {
        let (syntax, rope) = syntax(name, text);
        let is_tag = |span: &Span| {
            let mut keys = std::iter::once(&span.keys).chain(&span.outer);
            keys.any(|keys| matches!(keys.first(), Some(&("HTML_TAG" | "XML_TAG"))))
        };
        let mut found: Vec<Range<usize>> = Vec::new();
        for span in syntax.highlights(&rope, 0..rope.len_bytes()).into_iter().filter(is_tag) {
            match found.last_mut() {
                Some(last) if last.end == span.range.start => last.end = span.range.end,
                _ => found.push(span.range),
            }
        }
        found.into_iter().map(|range| rope.byte_slice(range).to_string()).collect()
    }

    #[test]
    fn whole_tags_have_a_background() {
        let html = "<!DOCTYPE html \"b c\"><p\n  id = 'a &lt; b' >c 1 < 2</p >";
        assert_eq!(on_tags("a.html", html), ["<!DOCTYPE", "html", "\"b c\"><p\n  id = 'a ", " b' >", "</p >"]);
        assert_eq!(on_tags("a.html", "<a><b c=\"d\"\n<i>e</i>"), ["<a><b c=\"d\"", "<i>", "</i>"]);
        let xml = "<?xml version=\"1.0\" ?><?b c=d ?>\n<!DOCTYPE a SYSTEM \"b\" [<!ENTITY c \"d\">]><a b=\"&c;\"/>";
        assert_eq!(on_tags("a.xml", xml), ["xml version=\"1.0\" ", "b", "c=d", "<!DOCTYPE", "a", "SYSTEM", "\"b\"", "<a b=\"", "\"/>"]);
        assert_eq!(on_tags("a.xml", "<?b?><a/>"), ["b", "<a/>"]);
        let jsx = "x = <A.B  c={d < 1 && <i />} {...e}>f</A.B>";
        assert_eq!(on_tags("a.jsx", jsx), ["<A.B  c=", "<i />", " ", ">", "</A.B>"]);
    }

    #[test]
    fn json_with_errors_keeps_its_colors() {
        let text = "{\n  \"a\": \"open,\n  \"b\": [1, tru\\],\n  /* c\n  d */ \"e\": \"\\x\"\n}";
        let (syntax, rope) = syntax("a.json", text);
        let found = shown(&syntax, &rope);
        for expected in
            [("\"a\"", "JSON.PROPERTY_KEY"), ("\"open,", "JSON.STRING"), ("\"b\"", "JSON.PROPERTY_KEY"), ("\\x", "JSON.INVALID_ESCAPE")]
        {
            assert!(found.iter().any(|(text, key)| (text.as_str(), *key) == expected), "{expected:?} in {found:?}");
        }
    }

    #[test]
    fn styles_of_markdown_go_over_those_around_them() {
        let (syntax, rope) = syntax("a.md", "## A `b`\n\n> *c **d***\n");
        let spans = syntax.highlights(&rope, 0..rope.len_bytes());
        let of = |text: &str| {
            let span = spans.iter().find(|span| rope.byte_slice(span.range.clone()) == text).unwrap_or_else(|| panic!("{text}"));
            let keys = std::iter::once(&span.keys).chain(&span.outer);
            keys.map(|keys| keys.first().copied().unwrap_or_default()).collect::<Vec<_>>()
        };
        assert_eq!(of("b"), ["MARKDOWN_CODE_SPAN", "MARKDOWN_HEADER_LEVEL_2"]);
        assert_eq!(of("`"), ["MARKDOWN_CODE_SPAN_MARKER"]);
        assert_eq!(of("d"), ["MARKDOWN_BOLD", "MARKDOWN_ITALIC", "MARKDOWN_TEXT", "MARKDOWN_BLOCK_QUOTE"]);
    }

    #[test]
    fn edits_give_the_same_tree_as_a_new_parse() {
        let (mut edited, mut rope) = syntax("a.rs", "fn main() {\n    let é = \"a\";\n    b()\n}\n");
        for (at, removed, inserted) in [(3, 4, "run"), (11, 0, "\n    // x\n"), (24, 6, ""), (0, 0, "/* "), (0, 3, "")] {
            let bytes = rope.char_to_byte(at)..rope.char_to_byte(at + removed);
            edited.edit(&rope, bytes, inserted);
            rope.remove(at..at + removed);
            rope.insert(at, inserted);
            // Before the parse too: the old tree must not be read out of bounds.
            edited.highlights(&rope, 0..rope.len_bytes());
            assert!(!edited.is_parsed() && edited.parse(&rope, None));
            let (fresh, _) = syntax("a.rs", &rope.to_string());
            assert_eq!(shown(&edited, &rope), shown(&fresh, &rope), "{rope}");
        }
    }

    #[test]
    fn clones_share_the_tree() {
        let syntax = Syntax::new(Language::for_path(Path::new("a.rs")).unwrap());
        let clone = syntax.clone();
        assert!(syntax.parse(&Rope::from_str("fn a() {}"), None) && clone.is_parsed());
    }

    /// `cargo test --release -p jolt-syntax -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn speed() {
        let text = std::fs::read_to_string("../jolt-editor/src/editor.rs").unwrap();
        for copies in [1, 10] {
            let start = Instant::now();
            let (mut syntax, mut rope) = syntax("a.rs", &text.repeat(copies));
            println!("{} KB: parse {:?}", rope.len_bytes() / 1024, start.elapsed());
            let middle = rope.line_to_byte(rope.len_lines() / 2);
            syntax.edit(&rope, middle..middle, "let x = 1;");
            rope.insert(rope.byte_to_char(middle), "let x = 1;");
            let start = Instant::now();
            syntax.parse(&rope, None);
            println!("  after an edit {:?}", start.elapsed());
            let end = rope.line_to_byte(rope.len_lines() / 2 + 80);
            let start = Instant::now();
            let spans = syntax.highlights(&rope, middle..end).len();
            println!("  80 lines, {spans} spans {:?}", start.elapsed());
        }
    }

    /// A here document's background is behind what is in it, up to its line breaks.
    #[test]
    fn here_documents_are_behind_their_variables() {
        let (syntax, rope) = syntax("a.sh", "cat << E\n x $a\nE\n");
        let spans = syntax.highlights(&rope, 9..15);
        let of = |span: &Span| (span.range.clone(), span.keys[0], span.outer.iter().map(|keys| keys[0]).collect::<Vec<_>>());
        let spans: Vec<_> = spans.iter().map(of).collect();
        let expected =
            [(9..12, "BASH.HERE_DOC", vec![]), (12..14, "BASH.VAR_USE", vec!["BASH.HERE_DOC"]), (14..15, "BASH.HERE_DOC", vec![])];
        assert_eq!(spans, expected);
    }
}
