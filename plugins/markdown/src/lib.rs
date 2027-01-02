//! The required Markdown client component. Cache one immutable parse per instance.
mod link;
use jolt_markdown::{Style, tree::Tree};
use std::cell::RefCell;
use std::ops::Range;

wit_bindgen::generate!({ world: "client-plugin", path: "../../crates/jolt-plugins/wit" });

struct Markdown;
export!(Markdown);

struct Snapshot {
    revision: u64,
    tree: Tree,
}

impl Snapshot {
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
            *current = Some(Snapshot { revision, tree });
        });
    }

    fn states(actions: Vec<String>, selections: Vec<Span>) -> Vec<ActionState> {
        CURRENT.with_borrow(|current| {
            let doc = current.as_ref().unwrap();
            let ranges: Vec<_> = selections.into_iter().map(|span| doc.chars(span)).collect();
            actions
                .iter()
                .map(|id| {
                    let state = if id == link::ID {
                        link::state(&doc.tree, &ranges)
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

    fn toggle(action: String, selection: Span, turn_on: bool, address: Option<String>) -> Option<Proposal> {
        CURRENT.with_borrow(|current| {
            let doc = current.as_ref()?;
            if action == link::ID {
                return Some(link::toggle(doc, doc.chars(selection), turn_on, address.as_deref()));
            }
            let changes = Style::from_action(&action)?.toggle(&doc.tree, doc.chars(selection), turn_on);
            let edits = changes
                .edits
                .into_iter()
                .map(|(range, text)| Replacement {
                    range: Span { start: doc.tree.char_to_byte(range.start) as u32, end: doc.tree.char_to_byte(range.end) as u32 },
                    text,
                })
                .collect();
            // All inserted delimiters are ASCII.
            Some(Proposal { placement: None, revision: doc.revision, edits, advance: changes.advance as u32 })
        })
    }
}
