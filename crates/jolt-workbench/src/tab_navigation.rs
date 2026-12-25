// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-impl/src/com/intellij/ide/actions/TabNavigationActionBase.java.

//! Going to another tab, of the editors or of a tool window.

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TabStep {
    Next,
    Previous,
    /// Counted from 0.
    At(usize),
    Last,
}

impl TabStep {
    /// The step that an action takes; none for another.
    pub fn of(id: &str) -> Option<Self> {
        Some(match id {
            "NextTab" => Self::Next,
            "PreviousTab" => Self::Previous,
            "GoToLastTab" => Self::Last,
            _ => Self::At(id.strip_prefix("GoToTab")?.parse::<usize>().ok()?.checked_sub(1)?),
        })
    }

    /// Whether it applies to `count` tabs of editors.
    pub fn is_enabled(self, count: usize) -> bool {
        match self {
            Self::Next | Self::Previous => count > 1,
            Self::At(index) => index < count,
            Self::Last => count > 0,
        }
    }

    /// Which of `count` tabs it leads to from the one at `selected`; the next and previous go round.
    pub fn target(self, selected: usize, count: usize) -> Option<usize> {
        let target = match self {
            Self::Next => (selected + 1) % count.max(1),
            Self::Previous => (selected + count).checked_sub(1)? % count.max(1),
            Self::At(index) => index,
            Self::Last => count.checked_sub(1)?,
        };
        (target < count).then_some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_lead_to_tabs() {
        let target = |id: &str, selected, count| TabStep::of(id).unwrap().target(selected, count);
        assert_eq!((target("NextTab", 2, 3), target("PreviousTab", 0, 3)), (Some(0), Some(2)));
        assert_eq!((target("GoToTab1", 2, 3), target("GoToTab4", 0, 3), target("GoToLastTab", 0, 3)), (Some(0), None, Some(2)));
        assert_eq!((target("NextTab", 0, 0), target("PreviousTab", 0, 0), target("GoToLastTab", 0, 0)), (None, None, None));
        assert_eq!((TabStep::of("GoToTab0"), TabStep::of("GotoTab1"), TabStep::of("GoToTab")), (None, None, None));
    }
}
