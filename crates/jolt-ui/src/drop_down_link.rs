// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/components/DropDownLink.kt.

//! A link with a chevron that opens a popup under it (`DropDownLink`).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, ElementId, IntoElement, ParentElement, Pixels, Point, RenderOnce, SharedString, Styled, Window, canvas, div, point, px,
};

use crate::ActiveTheme;
use crate::link_label::{ACTION_FOCUS_INSET, LinkLabel};
use crate::list_popup::ListStyle;

const CHEVRON: &str = "expui/general/chevronDown.svg";
/// From the link to its popup (`popupPoint`).
const POPUP_GAP: f32 = 4.;

type OpenHandler = Box<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct DropDownLink {
    id: ElementId,
    text: SharedString,
    on_open: OpenHandler,
    height: Option<f32>,
}

impl DropDownLink {
    /// `on_open` gets the link's bounds in the window.
    pub fn new(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        on_open: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { id: id.into(), text: text.into(), on_open: Box::new(on_open), height: None }
    }

    /// The height its place stretches it to: the text and the chevron, which alone can be clicked, are in the middle.
    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    /// The preferred size.
    pub fn size(text: &str, window: &Window, cx: &App) -> (f32, f32) {
        let (width, height) = LinkLabel::size(text, true, window, cx);
        (width + 2. * ACTION_FOCUS_INSET, height)
    }

    /// Where the popup of a link at `link` has its top left.
    pub fn popup_point(link: Bounds<Pixels>) -> Point<Pixels> {
        point(link.left(), link.bottom() + px(POPUP_GAP))
    }

    /// The same for a list to choose the link's text from, whose texts are under it, and the list's look
    /// (`calcHorizontalPopupShift`).
    pub fn list_place(link: Bounds<Pixels>, cx: &App) -> (Point<Pixels>, ListStyle) {
        let theme = cx.theme();
        let inner = theme.insets("Popup.Selection.innerInsets", crate::Insets::new(0, 8, 0, 8)).left;
        let shift = theme.px("Popup.Selection.leftRightInset", 8) + inner;
        let style = ListStyle { min_width: f32::from(link.size.width) + 2. * f32::from(shift), combo_box: true, ..Default::default() };
        (Self::popup_point(link) - point(shift, px(0.)), style)
    }
}

impl RenderOnce for DropDownLink {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (width, natural) = Self::size(&self.text, window, cx);
        let height = self.height.unwrap_or(natural);
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let (measured, on_open) = (bounds.clone(), self.on_open);
        let link = LinkLabel::new(self.id, self.text).icon_after(CHEVRON).action().opens_popup();
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .px(px(ACTION_FOCUS_INSET))
            .pt(px(((height - natural) / 2.).floor()))
            .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().left_0().top_0().size_full())
            .child(link.on_click(move |_, window, cx| on_open(bounds.get(), window, cx)))
    }
}
