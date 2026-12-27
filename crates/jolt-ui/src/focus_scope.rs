//! A container that can be asked whether the focus is in it, as Swing's `SwingUtilities.isDescendingFrom` asks. Unlike one
//! with `track_focus`, it doesn't take the focus when it is clicked.

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FocusHandle, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Window,
};

/// `handle.contains_focused` tells whether the focus is in `child`.
pub fn focus_scope<E: IntoElement>(handle: &FocusHandle, child: E) -> impl IntoElement + use<E> {
    FocusScope { handle: handle.clone(), child: child.into_any_element() }
}

struct FocusScope {
    handle: FocusHandle,
    child: AnyElement,
}

impl Element for FocusScope {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.set_focus_handle(&self.handle, cx);
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
