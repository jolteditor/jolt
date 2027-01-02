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
    text: Rope,
    tree: OnceCell<Tree>,
}

impl Snapshot {
    fn tree(&self) -> &Tree {
        self.tree.get_or_init(|| Tree::parse(&self.text.to_string()))
    }

    fn document(&self, tab_size: u32) -> Document {
        Document { rope: self.text.clone(), tab_size: tab_size.max(1) as usize }
    }

    fn update(&mut self, base: u64, revision: u64, change: Replacement) -> bool {
        if base != self.revision || base.checked_add(1) != Some(revision) {
            return false;
        }
        let start = change.range.start as usize;
        let end = change.range.end as usize;
        if start > end || end > self.text.len_bytes() {
            return false;
        }
        let range = self.text.byte_to_char(start)..self.text.byte_to_char(end);
        if self.text.char_to_byte(range.start) != start || self.text.char_to_byte(range.end) != end {
            return false;
        }
        self.tree.take();
        self.text.remove(range.clone());
        self.text.insert(range.start, &change.text);
        self.revision = revision;
        true
    }

    fn chars(&self, span: Span) -> Range<usize> {
        let index = |at| self.text.byte_to_char(at as usize);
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
            *current = Some(Snapshot { revision, text: Rope::from_str(&text), tree: OnceCell::new() });
        });
    }

    fn update(base: u64, revision: u64, change: Replacement) -> bool {
        CURRENT.with_borrow_mut(|current| current.as_mut().is_some_and(|doc| doc.update(base, revision, change)))
    }

    fn states(actions: Vec<String>, selections: Vec<SelectionInfo>) -> Vec<ActionState> {
        CURRENT.with_borrow(|current| {
            let doc = current.as_ref().unwrap();
            let carets: Vec<_> = selections.iter().map(|s| doc.text.byte_to_char(s.caret as usize)).collect();
            let ranges: Vec<_> = selections.into_iter().map(|s| doc.chars(s.range)).collect();
            let levels = OnceCell::new();
            let lists = OnceCell::new();
            actions
                .iter()
                .map(|id| {
                    let state = if id == link::ID {
                        link::state(doc.tree(), &ranges)
                    } else if let Some(level) = LEVEL_IDS.iter().position(|action| action == id) {
                        levels.get_or_init(|| headings::states(&doc.text, doc.tree(), &ranges))[level]
                    } else if let Some(kind) = LIST_IDS.iter().position(|action| action == id) {
                        lists.get_or_init(|| lists::states(&doc.text, &carets))[kind]
                    } else {
                        Style::from_action(id).map(|style| style.state(doc.tree(), &ranges)).unwrap_or_default()
                    };
                    ActionState { enabled: state.enabled, checked: state.on }
                })
                .collect()
        })
    }

    fn needs_address(selection: Span) -> bool {
        CURRENT.with_borrow(|current| {
            let doc = current.as_ref().unwrap();
            jolt_markdown::address(&doc.text.slice(doc.chars(selection)).to_string()).is_none()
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
                    headings::set(&mut changes, &doc.document(tab_size), doc.tree(), range, level as u8);
                }
                changes
            } else if let Some(kind) = LIST_IDS.iter().position(|id| *id == action) {
                KINDS[kind].toggle(&doc.document(tab_size), range, turn_on)
            } else {
                Style::from_action(&action)?.toggle(doc.tree(), range, turn_on)
            };
            let edits = changes
                .edits
                .into_iter()
                .map(|(range, text)| Replacement {
                    range: Span { start: doc.text.char_to_byte(range.start) as u32, end: doc.text.char_to_byte(range.end) as u32 },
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
