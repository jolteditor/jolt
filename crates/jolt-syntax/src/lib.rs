//! Syntax trees and highlighting with tree-sitter, in place of IntelliJ's lexers, PSI and TextMate
//! grammars (a deliberate difference: see `docs/architecture.md`). The colors are still the editor
//! color scheme's, by IntelliJ's keys.

mod addresses;
mod commands;
mod elements;
mod folding;
mod indents;
mod keys;
mod language;
mod markup;
mod moving;
mod place;
mod postfix;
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
pub use commands::Subject;
pub use elements::{Element, ElementKind};
pub use folding::{Fold, FoldKind};
pub use indents::{Depth, LineIndent};
pub use keys::{Keys, is_comment, is_more_telling, is_string};
pub use language::{Language, XML_EXTENSIONS};
pub use moving::{Between, Indent, Moved, Movement, element_movement};
pub use place::{CodePlace, Owners, PlaceKind, Variable};
pub use postfix::{Candidate, Creates};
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
        let mut painted = vec![None; range.len()];
        paint(self.language, tree, rope, &range, &mut painted, parsed, 0);
        let mut spans: Vec<Span> = Vec::new();
        for (i, keys) in painted.into_iter().enumerate() {
            let Some(keys) = keys else { continue };
            let at = range.start + i;
            match spans.last_mut() {
                Some(last) if last.range.end == at && std::ptr::eq(last.keys, keys) => last.range.end += 1,
                _ => spans.push(Span { range: at..at + 1, keys }),
            }
        }
        spans
    }
}

/// Sets the keys of `tree`'s captures in `painted`, the bytes `range`: an inner node's over an
/// outer one's, and for the same node a later rule's over an earlier one's.
fn paint(
    language: &'static Language,
    tree: &Tree,
    rope: &Rope,
    range: &Range<usize>,
    painted: &mut [Option<Keys>],
    parsed: Option<&Parsed>,
    depth: usize,
) {
    let Some(config) = language.config() else { return };
    let text = |node: Node| rope.get_byte_slice(node.byte_range()).into_iter().flat_map(|slice| slice.chunks()).map(str::as_bytes);
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(range.clone());
    let mut found = Vec::new();
    let mut matches = cursor.matches(&config.highlights, tree.root_node(), text);
    while let Some(found_match) = matches.next() {
        for capture in found_match.captures() {
            if let Some(keys) = config.keys[capture.index as usize] {
                let mut range = capture.node.byte_range();
                // Markdown's `<address>`: the brackets aren't part of the token (`MarkdownTokenTypes.AUTOLINK`).
                if matches!(capture.node.kind(), "uri_autolink" | "email_autolink") {
                    range = range.start + 1..range.end - 1;
                }
                found.push((range, found_match.pattern_index, keys));
                // `XmlNsPrefixAnnotator`.
                if let Some(prefix) = markup::prefix(rope, capture.node) {
                    found.push((prefix, found_match.pattern_index, &["XML_NS_PREFIX", "DEFAULT_INSTANCE_FIELD"]));
                }
                for entity in markup::entities_in_value(rope, capture.node) {
                    found.push((entity, found_match.pattern_index, keys::HTML_ENTITY));
                }
            }
        }
    }
    found.sort_by_key(|(node, pattern, _)| (node.start, std::cmp::Reverse(node.end), *pattern));
    for (node, _, keys) in found {
        let start = node.start.clamp(range.start, range.end) - range.start;
        let end = node.end.clamp(range.start, range.end) - range.start;
        painted[start..end.max(start)].fill(Some(keys));
    }

    let Some(parsed) = parsed.filter(|_| depth < MAX_DEPTH) else { return };
    for (embedded, tree) in embedded_trees(config, tree, rope, range, parsed) {
        paint(embedded, &tree, rope, range, painted, Some(parsed), depth + 1);
    }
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

/// Calls `show` with the text's tree, once it is parsed, and those of the texts in it.
fn for_each_tree(syntax: &Syntax, rope: &Rope, mut show: impl FnMut(&'static str, &Tree)) {
    let Some(parsed) = syntax.parsed.get() else { return };
    let mut open = vec![(syntax.language, parsed.tree.clone(), 0)];
    while let Some((language, tree, depth)) = open.pop() {
        show(language.name, &tree);
        if depth < MAX_DEPTH
            && let Some(config) = language.config()
        {
            let range = 0..rope.len_bytes();
            open.extend(
                embedded_trees(config, &tree, rope, &range, parsed).into_iter().map(|(language, tree)| (language, tree, depth + 1)),
            );
        }
    }
}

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
        check("a.py", "@cache\ndef run(a):\n    return go(None)", &[("@cache", "DEFAULT_METADATA"), ("run", declared), ("go", call)]);
        check("a.js", "function run() { return go(null) }", &[("run", declared), ("go", call), ("null", keyword)]);
        check("a.tsx", "const a: string = <b>{go()}</b>", &[("string", keyword), ("go", call)]);
        check("a.go", "func run() { go2(nil) }", &[("run", declared), ("go2", call), ("nil", keyword)]);
        check("a.java", "class A { int b; void run() { go(); } }", &[("int", keyword), ("run", declared), ("go", call)]);
        check("a.json", r#"{"a": "b", "c": 1}"#, &[(r#""a""#, "DEFAULT_INSTANCE_FIELD"), (r#""b""#, "DEFAULT_STRING")]);
        check("a.toml", "[a.b]\nc = \"d\"", &[("a", keyword), ("c", "DEFAULT_INSTANCE_FIELD"), ("\"d\"", "DEFAULT_STRING")]);
        check("a.yml", "a: b # c", &[("a", "YAML_SCALAR_KEY"), ("b", ""), ("# c", "DEFAULT_LINE_COMMENT")]);
        check("a.sh", "run() { go; }", &[("run", declared), ("go", call)]);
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
                ("=\"a ", "DEFAULT_STRING"),
                ("&quot;", "HTML_ENTITY_REFERENCE"),
                (" & b\"", "DEFAULT_STRING"),
                ("&lt;", "HTML_ENTITY_REFERENCE"),
            ],
        );
        check(
            "a.md",
            "# Title\n\nSome *text* and `code`.\n\n```rust\nfn run() {}\n```\n",
            &[("*", "DEFAULT_KEYWORD"), ("text", "MARKDOWN_ITALIC"), ("code", "MARKDOWN_CODE_SPAN"), ("fn", "DEFAULT_KEYWORD")],
        );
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
}
