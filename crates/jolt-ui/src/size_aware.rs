//! Fill the parent's allocation and build a subtree from that same frame's dimensions.
//! Like UniformList, the child is a layout root. It can't affect its parent's intrinsic size.

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Size,
    Style, Window, relative, size,
};

pub fn size_aware<R: IntoElement>(build: impl FnOnce(Size<Pixels>, &mut Window, &mut App) -> R + 'static) -> impl IntoElement {
    with_allocation(move |bounds, window, cx| build(bounds.size, window, cx))
}

/// The same with where the allocation is in the window.
pub fn with_allocation<R: IntoElement>(build: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> R + 'static) -> impl IntoElement {
    SizeAware(Some(move |bounds, window: &mut Window, cx: &mut App| build(bounds, window, cx).into_any_element()))
}

/// Room as wide as the parent, and as high as `height` says for that width.
pub fn height_for_width(height: impl Fn(Pixels, &mut Window, &mut App) -> Pixels + 'static) -> impl IntoElement {
    HeightForWidth(Some(height))
}

struct HeightForWidth<F>(Option<F>);

impl<F: Fn(Pixels, &mut Window, &mut App) -> Pixels + 'static> Element for HeightForWidth<F> {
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
        _: &mut App,
    ) -> (LayoutId, ()) {
        let height = self.0.take().expect("the element is laid out once");
        let style = Style { size: Size { width: relative(1.).into(), height: gpui::Length::Auto }, ..Default::default() };
        let measure = move |known: Size<Option<Pixels>>, available: Size<AvailableSpace>, window: &mut Window, cx: &mut App| {
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(width) => width,
                AvailableSpace::MinContent | AvailableSpace::MaxContent => Pixels::ZERO,
            });
            size(width, known.height.unwrap_or_else(|| height(width, window, cx)))
        };
        (window.request_measured_layout(style, measure), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

struct SizeAware<F>(Option<F>);

impl<F: FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> AnyElement + 'static> Element for SizeAware<F> {
    type RequestLayoutState = ();
    type PrepaintState = AnyElement;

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
        let style = Style { size: size(relative(1.).into(), relative(1.).into()), ..Default::default() };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let build = self.0.take().expect("size-aware element prepainted twice");
        let mut child = build(bounds, window, cx);
        child.layout_as_root(bounds.size.map(AvailableSpace::Definite), window, cx);
        child.prepaint_at(bounds.origin, window, cx);
        child
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        child.paint(window, cx);
    }
}
