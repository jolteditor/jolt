//! Typing the start of an item's text, which a combo box and a list without a speed search go to.

use std::time::{Duration, Instant};

use gpui::Keystroke;

/// `ComboBox.timeFactor` and `List.timeFactor`: how long after a letter the next one goes on with it.
const PAUSE: Duration = Duration::from_millis(1000);

/// What was typed last, and when.
#[derive(Default)]
pub(crate) struct TypeAhead(Option<(String, Instant)>);

impl TypeAhead {
    /// What a key types here, if it does.
    pub fn letter(keystroke: &Keystroke) -> Option<&str> {
        let modifiers = keystroke.modifiers;
        let types = !modifiers.control && !modifiers.platform && !modifiers.alt;
        keystroke.key_char.as_deref().filter(|text| types && !text.is_empty() && text.chars().all(|c| !c.is_control()))
    }

    /// The one of `count` items that `letter` goes to, by their texts.
    pub fn find(&mut self, letter: &str, count: usize, selected: Option<usize>, text: impl Fn(usize) -> Option<String>) -> Option<usize> {
        let now = Instant::now();
        let before = self.0.take().filter(|(_, at)| now.duration_since(*at) < PAUSE);
        let typed = before.map(|(typed, _)| typed).unwrap_or_default() + letter;
        let found = typed_item(count, text, &typed, selected);
        self.0 = Some((typed, now));
        found
    }
}

/// The item that typed letters choose: the next one that starts with them, from `selected` on. A letter typed again goes on to the
/// next item with it.
fn typed_item(count: usize, text: impl Fn(usize) -> Option<String>, typed: &str, selected: Option<usize>) -> Option<usize> {
    let mut letters = typed.chars();
    let first = letters.next()?;
    let after = selected.map_or(0, |selected| selected + 1);
    let (prefix, start) = match letters.next() {
        Some(_) if typed.chars().all(|letter| letter == first) => (first.to_string(), after),
        Some(_) => (typed.to_owned(), selected.unwrap_or(0)),
        None => (typed.to_owned(), after),
    };
    let prefix = prefix.to_lowercase();
    let starts = |index: &usize| text(*index).is_some_and(|text| text.to_lowercase().starts_with(&prefix));
    (0..count).map(|index| (start + index) % count).find(starts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_choose_the_next_item_that_starts_with_them() {
        let items = ["Space", "Tab", "Enter", "Shift", "Custom..."];
        let found = |typed: &str, selected: Option<usize>| typed_item(items.len(), |index| Some(items[index].to_owned()), typed, selected);
        assert_eq!(found("s", None), Some(0));
        assert_eq!(found("s", Some(1)), Some(3));
        assert_eq!(found("s", Some(3)), Some(0));
        // A letter typed twice goes on, as different ones make a longer start.
        assert_eq!(found("ss", Some(3)), Some(0));
        assert_eq!(found("sh", Some(0)), Some(3));
        assert_eq!(found("sp", Some(0)), Some(0));
        assert_eq!(found("x", Some(0)), None);
        assert_eq!(typed_item(0, |_| None, "x", Some(0)), None);
    }
}
