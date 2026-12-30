//! Keys that come from another program.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use crate::Keys;

/// How many lists are kept. All languages together have some hundred.
const MOST: usize = 4096;

/// The keys with these names. They are kept for good, as those in the code are.
pub fn known_keys(names: &[String]) -> Keys {
    static KNOWN: LazyLock<Mutex<HashMap<Vec<String>, Keys>>> = LazyLock::new(Mutex::default);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(keys) = known.get(names) {
        return keys;
    }
    if known.len() == MOST {
        return &[];
    }
    let keys: Vec<&'static str> = names.iter().map(|name| &*name.clone().leak()).collect();
    let keys: Keys = keys.leak();
    known.insert(names.to_vec(), keys);
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_names_are_the_same_keys() {
        let names = ["DEFAULT_KEYWORD".to_owned(), "OTHER".to_owned()];
        let keys = known_keys(&names);
        assert_eq!(keys, ["DEFAULT_KEYWORD", "OTHER"]);
        assert!(std::ptr::eq(keys, known_keys(&names)));
        assert!(crate::is_comment(known_keys(&["DEFAULT_LINE_COMMENT".to_owned()])));
    }
}
