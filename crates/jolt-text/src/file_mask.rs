// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/find/impl/FindInProjectUtil.java (createFileMaskCondition).

//! The file masks of a search.

/// `createFileMaskCondition`: "*.js, !*_min.js" takes the names one mask matches and none after a
/// "!" does, whatever their case.
pub struct FileMask {
    masks: Vec<regex::Regex>,
    excluded: Vec<regex::Regex>,
}

impl FileMask {
    pub fn new(filter: &str) -> Self {
        let (mut masks, mut excluded) = (Vec::new(), Vec::new());
        // `StringUtil.split` leaves empty parts out.
        for mask in filter.split(',').filter(|mask| !mask.is_empty()).map(str::trim) {
            let (list, mask) = match mask.strip_prefix('!') {
                Some(mask) => (&mut excluded, mask),
                None => (&mut masks, mask),
            };
            let pattern = regex::escape(mask).replace(r"\*", ".*").replace(r"\?", ".");
            list.extend(regex::Regex::new(&format!("(?i)^{pattern}$")));
        }
        Self { masks, excluded }
    }

    pub fn takes(&self, name: &str) -> bool {
        (self.masks.is_empty() || self.masks.iter().any(|mask| mask.is_match(name)))
            && !self.excluded.iter().any(|mask| mask.is_match(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_take_and_exclude() {
        let mask = FileMask::new("*.js, !*_min.js");
        assert!(mask.takes("a.js") && mask.takes("A.JS"));
        assert!(!mask.takes("a_min.js") && !mask.takes("a.jsx"));
        let mask = FileMask::new("!*.lock");
        assert!(mask.takes("a.rs") && !mask.takes("Cargo.lock"));
        assert!(FileMask::new("").takes("any") && FileMask::new("a?.r+").takes("ab.r+"));
    }
}
