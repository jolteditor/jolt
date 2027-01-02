//! The required Markdown client component. Cache one immutable parse per instance.
mod headings;
mod link;
mod lists;
use jolt_markdown::{Changes, KINDS, LEVEL_IDS, LIST_IDS, Rope};
use jolt_markdown::{Style, tree::Tree};
use lists::ListAction;
use std::cell::{OnceCell, RefCell};
use std::ops::Range;

struct Document {
    rope: Rope,
    tab_size: usize,
}
impl Document {
    fn line(&self, line: usize) -> String {
        self.rope.line(line).to_string()
    }
    fn text(&self, start: usize, end: usize) -> String {
        self.rope.slice(start..end).to_string()
    }
}
fn line_range(document: &Document, line: usize) -> (usize, usize) {
    let start = document.rope.line_to_char(line);
    let mut end = start + document.rope.line(line).len_chars();
    while end > start && matches!(document.rope.char(end - 1), '\n' | '\r') {
        end -= 1;
    }
    (start, end)
}

wit_bindgen::generate!({ world: "client-plugin", path: "../../crates/jolt-plugins/wit" });

struct Markdown;
export!(Markdown);

struct Snapshot {
    revision: u64,
    tree: Tree,
    lines: OnceCell<Rope>,
}

impl Snapshot {
    fn lines(&self) -> &Rope {
        self.lines.get_or_init(|| Rope::from_str(&self.tree.text.iter().collect::<String>()))
    }
    fn document(&self, tab_size: u32) -> Document {
        Document { rope: self.lines().clone(), tab_size: tab_size.max(1) as usize }
    }

    fn chars(&self, span: Span) -> Range<usize> {
        let index = |at| self.tree.byte_to_char(at as usize);
        index(span.start)..index(span.end)
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Snapshot>> = const { RefCell::new(None) };
}

impl Guest for Markdown {
    fn initialize() -> String {
        "markdown".into()
    }

    fn snapshot(revision: u64, text: String) {
        CURRENT.with_borrow_mut(|current| {
            *current = None;
            let tree = Tree::parse(&text);
            *current = Some(Snapshot { revision, tree, lines: OnceCell::new() });
        });
    }

    fn states(actions: Vec<String>, selections: Vec<SelectionInfo>) -> Vec<ActionState> {
        CURRENT.with_borrow(|current| {
            let doc = current.as_ref().unwrap();
            let carets: Vec<_> = selections.iter().map(|s| doc.tree.byte_to_char(s.caret as usize)).collect();
            let ranges: Vec<_> = selections.into_iter().map(|s| doc.chars(s.range)).collect();
            let levels = OnceCell::new();
            let lists = OnceCell::new();
            actions
                .iter()
                .map(|id| {
                    let state = if id == link::ID {
                        link::state(&doc.tree, &ranges)
                    } else if let Some(level) = LEVEL_IDS.iter().position(|action| action == id) {
                        levels.get_or_init(|| headings::states(doc.lines(), &doc.tree, &ranges))[level]
                    } else if let Some(kind) = LIST_IDS.iter().position(|action| action == id) {
                        lists.get_or_init(|| lists::states(doc.lines(), &carets))[kind]
                    } else {
                        Style::from_action(id).map(|style| style.state(&doc.tree, &ranges)).unwrap_or_default()
                    };
                    ActionState { enabled: state.enabled, checked: state.on }
                })
                .collect()
        })
    }

    fn needs_address(selection: Span) -> bool {
        CURRENT.with_borrow(|current| {
            let doc = current.as_ref().unwrap();
            jolt_markdown::address(&doc.tree.text[doc.chars(selection)].iter().collect::<String>()).is_none()
        })
    }

    fn toggle(action: String, selection: Span, turn_on: bool, address: Option<String>, tab_size: u32) -> Option<Proposal> {
        CURRENT.with_borrow(|current| {
            let doc = current.as_ref()?;
            if action == link::ID {
                return Some(link::toggle(doc, doc.chars(selection), turn_on, address.as_deref()));
            }
            let range = doc.chars(selection);
            let changes = if let Some(level) = LEVEL_IDS.iter().position(|id| *id == action) {
                let mut changes = Changes::default();
                if turn_on {
                    headings::set(&mut changes, &doc.document(tab_size), &doc.tree, range, level as u8);
                }
                changes
            } else if let Some(kind) = LIST_IDS.iter().position(|id| *id == action) {
                KINDS[kind].toggle(&doc.document(tab_size), range, turn_on)
            } else {
                Style::from_action(&action)?.toggle(&doc.tree, range, turn_on)
            };
            let edits = changes
                .edits
                .into_iter()
                .map(|(range, text)| Replacement {
                    range: Span { start: doc.tree.char_to_byte(range.start) as u32, end: doc.tree.char_to_byte(range.end) as u32 },
                    text,
                })
                .collect();
            // All inserted delimiters are ASCII.
            Some(Proposal {
                extend_start: changes.extend_start,
                placement: None,
                revision: doc.revision,
                edits,
                advance: changes.advance as u32,
            })
        })
    }
}
