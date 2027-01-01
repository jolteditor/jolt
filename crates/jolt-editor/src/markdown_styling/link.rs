//! A link from the selected text, and back (`MarkdownCreateLinkAction`).

use std::ops::Range;

use super::tree::{Kind, Node, Tree};
use super::{Draft, State};
use crate::editor::caret_state::CaretState;
use crate::smart_keys::markdown_pasting::address;

/// `obtainSelectedLinkElement`
fn around<'a>(tree: &'a Tree, caret: &CaretState<usize>) -> Option<&'a Node> {
    let (start, end) = caret.selection();
    let node = tree.around(start, start, |kind| kind == Kind::InlineLink)?;
    let is_in = if caret.selects() { end <= node.range.end } else { caret.caret > node.range.start };
    is_in.then_some(node)
}

/// `isSelected`: on where all carets are in links, and nothing to do where only some are.
pub fn state(tree: &Tree, carets: &[CaretState<usize>]) -> State {
    let links = carets.iter().filter(|caret| around(tree, caret).is_some()).count();
    State { enabled: links == 0 || links == carets.len(), on: links == carets.len() }
}

/// `wrapSelectionWithLink`: the caret goes to what is missing, the address or the text. `copied` is an address in the clipboard.
pub fn wrap(draft: &mut Draft, caret: usize, copied: Option<&str>) {
    let selection = draft.selection(caret);
    let selected = draft.document.text(selection.start, selection.end);
    let start = selection.start;
    if let Some(address) = address(&selected) {
        draft.replace(selection, &format!("[]({address})"));
        return draft.move_caret(caret, start + 1);
    }
    let place = start + selection.len() + 3;
    draft.replace(selection, &format!("[{selected}]()"));
    draft.move_caret(caret, place);
    if let Some(copied) = copied {
        draft.replace(place..place, copied);
        let end = place + copied.chars().count();
        draft.carets[caret] = CaretState::selecting((place, end), place);
    }
}

/// `setSelected` of a link that is one: its text stays.
pub fn unwrap_all(draft: &mut Draft) {
    let tree = Tree::parse(&draft.document.contents());
    let mut order: Vec<usize> = (0..draft.carets.len()).collect();
    order.sort_by_key(|caret| std::cmp::Reverse(draft.carets[*caret].caret));
    let mut done: Vec<Range<usize>> = Vec::new();
    for caret in order {
        let Some(node) = around(&tree, &draft.carets[caret]).filter(|node| !done.contains(&node.range)) else { continue };
        done.push(node.range.clone());
        // `LINK_TEXT` without its brackets.
        let is_text = |text: &&Node| text.kind == Kind::LinkText && text.range.start == node.range.start;
        let text = tree.nodes.iter().find(is_text).map_or(0..0, |text| text.range.start + 1..text.range.end - 1);
        let own = draft.carets[caret];
        // The bracket before the text is gone.
        let place = |at: usize| at.saturating_sub(1).clamp(node.range.start, node.range.start + text.len());
        let (start, end) = own.selection();
        let (start, end) = (place(start), place(end));
        if start == end {
            draft.move_caret(caret, own.caret.saturating_sub(1));
        }
        draft.replace(node.range.clone(), &tree.text[text].iter().collect::<String>());
        if start != end {
            draft.carets[caret] = CaretState::selecting((start, end), draft.carets[caret].caret);
        }
    }
}
