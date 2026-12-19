//! Marks for UI that shows but doesn't work yet: a dashed purple outline painted over an element,
//! outside the layout, so what is left to port stays visible while Jolt is being built. This is
//! Jolt's own development aid, not an IntelliJ port; `JOLT_UNPORTED_MARKS=0` hides the marks.

use gpui::{AnyElement, Div, IntoElement, ParentElement as _, Stateful, Styled as _, div, px};

/// The marks' color.
const MARK_COLOR: u32 = 0xB45CFF;

/// Whether the marks show: unless `JOLT_UNPORTED_MARKS` is `0`.
pub fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("JOLT_UNPORTED_MARKS").map_or(true, |value| value != "0"))
}

/// The mark: a dashed outline over its parent's bounds, which takes no input.
pub fn overlay() -> Div {
    div().absolute().top_0().left_0().right_0().bottom_0().border_1().border_dashed().border_color(gpui::rgb(MARK_COLOR)).rounded(px(3.))
}

/// `element` with the mark over it, or `element` unchanged when `unported` is false or the marks
/// are hidden.
pub fn wrap(element: impl IntoElement, unported: bool) -> AnyElement {
    if unported && enabled() {
        div().relative().flex_none().child(element).child(overlay()).into_any_element()
    } else {
        element.into_any_element()
    }
}

/// Marks a positioned element (relative or absolute) as unported: the outline over it, its
/// layout unchanged.
pub trait Unported: Sized {
    fn unported(self) -> Self;
}

impl Unported for Div {
    fn unported(self) -> Self {
        if enabled() { self.child(overlay()) } else { self }
    }
}

impl Unported for Stateful<Div> {
    fn unported(self) -> Self {
        if enabled() { self.child(overlay()) } else { self }
    }
}
