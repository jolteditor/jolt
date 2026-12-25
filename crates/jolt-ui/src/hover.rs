//! Which hover an element shows: usually the pointer's, but not while something is dragged.

use gpui::{InteractiveElement, Refineable as _, SharedString, StyleRefinement, Styled};

#[derive(Clone)]
pub enum Hover {
    /// The pointer over the element with this `group`.
    Of(SharedString),
    /// Hovered, wherever the pointer is.
    Shown,
    /// Not hovered, wherever the pointer is.
    Hidden,
}

impl Hover {
    /// Gives `element` a style while it is hovered.
    pub fn style<E: Styled + InteractiveElement>(self, mut element: E, style: impl FnOnce(StyleRefinement) -> StyleRefinement) -> E {
        match self {
            Self::Of(group) => element.group_hover(group, style),
            Self::Shown => {
                element.style().refine(&style(StyleRefinement::default()));
                element
            }
            Self::Hidden => element,
        }
    }
}

impl From<SharedString> for Hover {
    fn from(group: SharedString) -> Self {
        Self::Of(group)
    }
}
