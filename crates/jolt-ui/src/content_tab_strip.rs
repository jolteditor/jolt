// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/TabContentLayout.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/ContentTabLabel.java (paintFadeout)

//! A tool window header's row of content tabs (`TabContentLayout`): the tabs that do not fit are
//! scrolled by the wheel or the thin bar over them, those cut off fade out, and the header's
//! button lists them.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, canvas, div, fill, linear_color_stop, linear_gradient, point, px, size,
};

use crate::ActiveTheme as _;
use crate::current_theme::tool_window;
use crate::scrollbar::{ScrollRange, TabsScrollBar};

/// `TabLayout.DEADZONE_FOR_DECLARE_TAB_HIDDEN`: a tab cut off by no more than this isn't hidden.
const HIDDEN_DEADZONE: Pixels = px(10.);
/// `ide.editor.tabs.fadeout.width`.
const FADEOUT_WIDTH: Pixels = px(10.);
/// `TabContentLayout.MORE_ICON_BORDER`.
const MORE_ICON_BORDER: Pixels = px(6.);
/// The scroll bar's place under the row's top edge (`updateScrollBar`).
const BAR_TOP: Pixels = px(1.);

/// The last layout (`LayoutData`).
#[derive(Default)]
struct Layout {
    /// What tells the selected tab from the others.
    selected: Option<u64>,
    hovered: bool,
    /// The tabs not entirely in view.
    hidden: Vec<usize>,
    /// The row's bounds in the window.
    area: Bounds<Pixels>,
}

pub struct ContentTabStrip {
    handle: ScrollHandle,
    bar: TabsScrollBar,
    layout: Rc<RefCell<Layout>>,
}

/// The offset that brings a tab into an area `width` wide with the least scrolling; its left side
/// for one wider than the area (`scrollToTab`).
fn scrolled_to(offset: Pixels, tab: (Pixels, Pixels), width: Pixels) -> Pixels {
    let (start, tab_width) = tab;
    if start < offset || tab_width > width {
        start
    } else if start + tab_width > offset + width {
        start + tab_width - width
    } else {
        offset
    }
}

impl ContentTabStrip {
    pub fn new(cx: &mut App) -> Self {
        let handle = ScrollHandle::new();
        let bar = TabsScrollBar::new(&handle, false, cx);
        Self { handle, bar, layout: Rc::default() }
    }

    /// The tabs that don't fit, for the button listing them, which shows while there are any
    /// (`canShowMorePopup`).
    pub fn hidden(&self) -> Vec<usize> {
        self.layout.borrow().hidden.clone()
    }

    /// Where a tab is in the window, to show something under it.
    pub fn tab_bounds(&self, index: usize) -> Option<Bounds<Pixels>> {
        let tab = self.handle.bounds_for_item(index)?;
        Some(Bounds::new(tab.origin + self.handle.offset(), tab.size))
    }

    /// Where their popup shows, in the window (`morePopupOffset`).
    pub fn popup_origin(&self) -> Point<Pixels> {
        let area = self.layout.borrow().area;
        point(area.right() + MORE_ICON_BORDER, area.bottom())
    }

    /// The row of tabs. The selected one is given with what tells it from the others also when their places change.
    pub fn render(&self, tabs: Vec<AnyElement>, selected: Option<(usize, u64)>, cx: &App) -> gpui::Div {
        let background = tool_window::background(cx.theme());
        let (bar, range) = (self.bar.bar().clone(), self.bar.bar().read(cx).range());
        let (handle, layout, count) = (self.handle.clone(), self.layout.clone(), tabs.len());
        let arrange = canvas(
            move |_, window, _| {
                let area = handle.bounds();
                let most = handle.max_offset().x;
                let mut offset = -handle.offset().x;
                let tab = |index: usize| handle.bounds_for_item(index).map(|tab| (tab.left() - area.left(), tab.size.width));
                let mut layout = layout.borrow_mut();
                let selected_id = selected.map(|(_, id)| id);
                let other_selected = layout.selected != selected_id;
                let changed = other_selected || layout.area.size != area.size;
                if most <= px(0.) {
                    offset = px(0.);
                } else if (other_selected || !layout.hovered)
                    && let Some(tab) = selected.and_then(|(index, _)| tab(index))
                {
                    // `ContentManagerImpl` takes the old selection away first, and with nothing selected the layout scrolls to the
                    // first tab.
                    let from = if other_selected { px(0.) } else { offset };
                    offset = scrolled_to(from, tab, area.size.width);
                }
                offset = offset.clamp(px(0.), most.max(px(0.)));
                let hidden: Vec<usize> = (0..if most > px(0.) { count } else { 0 })
                    .filter(|index| {
                        tab(*index).is_some_and(|(start, width)| {
                            start < offset - HIDDEN_DEADZONE || start + width > offset + area.size.width + HIDDEN_DEADZONE
                        })
                    })
                    .collect();
                if changed || offset != -handle.offset().x || hidden != layout.hidden {
                    handle.set_offset(point(-offset, handle.offset().y));
                    window.request_animation_frame();
                }
                range.set(ScrollRange { content: area.size.width + most, viewport: area.size.width, offset });
                (layout.selected, layout.area, layout.hidden) = (selected_id, area, hidden);
                (offset, most)
            },
            move |bounds, (offset, most), window, _| {
                let mut fade = |x: Pixels, angle: f32| {
                    let gradient = linear_gradient(angle, linear_color_stop(background, 0.), linear_color_stop(background.opacity(0.), 1.));
                    window.paint_quad(fill(Bounds::new(point(x, bounds.top()), size(FADEOUT_WIDTH, bounds.size.height)), gradient));
                };
                if offset > px(0.) {
                    fade(bounds.left(), 90.);
                }
                if offset < most {
                    fade(bounds.right() - FADEOUT_WIDTH, 270.);
                }
            },
        );
        let (hovered, toggled) = (self.layout.clone(), bar.clone());
        div()
            .relative()
            .flex_initial()
            .min_w_0()
            .h_full()
            .child(
                div()
                    .id("content-tab-strip")
                    .h_full()
                    .flex()
                    .items_center()
                    .overflow_x_scroll()
                    .track_scroll(&self.handle)
                    // `TabContentLayout`'s own listener: the tabs keep the wheel, also with nothing to scroll.
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_hover(move |on, _, cx| {
                        hovered.borrow_mut().hovered = *on;
                        TabsScrollBar::toggle(&toggled, *on, cx);
                    })
                    .children(tabs),
            )
            .child(arrange.absolute().top_0().left_0().size_full())
            .child(div().absolute().top(BAR_TOP).left_0().right_0().h(TabsScrollBar::THICKNESS).child(bar).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolls_a_tab_into_view_by_the_least() {
        let to = |offset: f32, start: f32, tab: f32| f32::from(scrolled_to(px(offset), (px(start), px(tab)), px(100.)));
        assert_eq!(to(0., 80., 50.), 30.);
        assert_eq!(to(60., 20., 50.), 20.);
        assert_eq!(to(20., 40., 50.), 20.);
        assert_eq!(to(0., 40., 150.), 40.);
    }
}
