// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/IdeStatusBarImpl.kt (WidgetDragHelper, WidgetDropPlaceholder)
// - platform/platform-api/src/com/intellij/ui/MouseDragHelper.java

//! Dragging a widget of the status bar to another place: its image follows the pointer, and an empty place among the others shows where
//! it lands.

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement as _,
    Pixels, Point, Render, Styled as _, Subscription, Window, div, px,
};
use jolt_ui::drag_image::{DragLook, DragWindow};
use jolt_ui::popup_window::{self, PopupCornerType};
use jolt_ui::{ActiveTheme as _, UiSettings};

use super::{StatusBar, Widget};

/// `MouseDragHelper.DRAG_START_DEADZONE`.
const DRAG_START_DEADZONE: f64 = 7.;
/// `ToolWindowDragHelper.THUMB_OPACITY`.
const THUMB_OPACITY: f32 = 0.85;
/// `WidgetDropPlaceholder.paintComponent`'s inset at the top and the bottom, with round corners.
const PLACEHOLDER_INSET: f32 = 2.;

/// The left button is down on a widget.
pub(super) struct Press {
    pub widget: &'static str,
    pub at: Point<Pixels>,
    /// It went far enough once, whether a drag began by that or not (`MouseDragHelper.myDraggingNow`).
    has_moved: bool,
}

impl Press {
    pub fn new(widget: &'static str, at: Point<Pixels>) -> Self {
        Self { widget, at, has_moved: false }
    }
}

pub(super) struct Drag {
    widget: &'static str,
    /// The widget's size, which the place for it has (`WidgetDropPlaceholder.dropSize`).
    size: gpui::Size<Pixels>,
    /// From its top left to the pointer (`initialOffset`).
    grab: Point<Pixels>,
    image: Entity<DragImage>,
    /// Where it lands among the other widgets (`dropIndex`).
    index: usize,
    /// Escape ends it (`MouseDragHelper.dispatchKeyEvent`).
    _escape: Subscription,
}

/// The widget following the pointer in a window of its own (`WidgetDragImageDialog`); where there can be none (Wayland), over the frame.
struct DragImage {
    widget: Entity<WidgetImage>,
    popup: Option<std::rc::Rc<DragWindow>>,
    bounds: Bounds<Pixels>,
}

/// A picture of a widget (`createThumbnailDragImage`).
struct WidgetImage(Widget);

impl Render for WidgetImage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (size, metrics) = super::font(cx);
        let height = super::content_height(&metrics, cx.theme());
        let content = self.0.content(height, &metrics, window, cx);
        let theme = cx.theme();
        let insets = super::widget_insets(theme);
        div()
            // The whole window, which is a little larger than the widget where the UI is scaled.
            .size_full()
            // `JDialog.dialogInit`.
            .bg(theme.color_or("control", if theme.is_dark() { 0x3C3F41 } else { 0xDFDFDF }))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(size)
            // It is pressed while the picture is taken.
            .text_color(jolt_ui::current_theme::status_bar::widget_pressed_foreground(theme))
            .pl(px(insets.left as f32))
            .child(div().flex().h(px(height as f32)).child(content))
    }
}

impl DragImage {
    fn new(widget: Widget, bounds: Bounds<Pixels>, window: &Window, cx: &mut App) -> Entity<Self> {
        let widget = cx.new(|_| WidgetImage(widget));
        cx.new(|cx| {
            // `isRoundedTabDuringDrag`, and a dialog's shadow.
            let radius = cx.theme().is_islands().then(|| popup_window::corner_radius(PopupCornerType::RoundedWindow, cx));
            let look = DragLook { opacity: THUMB_OPACITY, shadow: true, radius };
            let popup = DragWindow::open_at(widget.clone(), bounds, look, window, cx);
            Self { widget, popup, bounds }
        })
    }

    fn place(&mut self, bounds: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) {
        self.bounds = bounds;
        if let Some(popup) = &self.popup {
            popup.place(window, bounds, cx);
        }
    }

    /// The image in the frame, where it has no window.
    fn in_frame(&self) -> Option<AnyElement> {
        let image = || div().w(self.bounds.size.width).h(self.bounds.size.height).opacity(THUMB_OPACITY).child(self.widget.clone());
        let anchored = || gpui::anchored().position(self.bounds.origin).child(image());
        self.popup.is_none().then(|| gpui::deferred(anchored()).into_any_element())
    }
}

/// `dropIndexAt`: the place among `others` for a widget with its center at `center`. Another one keeps its place until the center is past
/// its own middle; one that doesn't show is passed.
fn drop_index(others: &[&'static str], center: f32, middle: impl Fn(&str) -> Option<f32>) -> usize {
    others.iter().position(|other| middle(other).is_some_and(|middle| center <= middle)).unwrap_or(others.len())
}

impl StatusBar {
    pub(super) fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub(super) fn is_dragged(&self, widget: &str) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.widget == widget)
    }

    /// The widgets that are turned on, in their order (`visibleRightWidgets`), and without the one dragged (`dragOrder`).
    fn others(&self, dragged: &str, cx: &App) -> Vec<&'static str> {
        self.registered(cx).into_iter().filter(|widget| *widget != dragged).collect()
    }

    /// Before which of the widgets `shown` the one that is dragged leaves its room.
    pub(super) fn drop_place(&self, shown: &[&'static str], cx: &App) -> usize {
        let Some(drag) = &self.drag else { return shown.len() };
        let before = self.others(drag.widget, cx);
        let before = &before[..drag.index.min(before.len())];
        shown.iter().filter(|widget| before.contains(widget)).count()
    }

    /// `WidgetDropPlaceholder`.
    pub(super) fn placeholder(&self, cx: &App) -> AnyElement {
        let size = self.drag.as_ref().map(|drag| drag.size).unwrap_or_default();
        let theme = cx.theme();
        let radius = jolt_ui::current_theme::main_toolbar::button_radius(theme);
        let (inset, radius) = if theme.is_islands() { (px(PLACEHOLDER_INSET), radius) } else { (px(0.), px(0.)) };
        let area = div().size_full().rounded(radius).bg(crate::editor_area::tab_drag::drop_area_background(theme));
        div().flex_none().w(size.width).h(size.height).py(inset).child(area).into_any_element()
    }

    pub(super) fn drag_image(&self, cx: &App) -> Option<AnyElement> {
        self.drag.as_ref()?.image.read(cx).in_frame()
    }

    /// `MouseDragHelper.mouseDragged`, then `processDrag`.
    pub(super) fn mouse_moved(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(press) = &mut self.press else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            // The release went elsewhere.
            return self.end_drag(cx);
        }
        if !press.has_moved {
            if (event.position - press.at).magnitude() < DRAG_START_DEADZONE {
                return;
            }
            press.has_moved = true;
            if UiSettings::may_drag(window, cx) {
                self.start_drag(window, cx);
            }
        }
        if UiSettings::may_drag(window, cx) {
            self.relocate(event.position, window, cx);
        }
    }

    fn start_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(press) = &self.press else { return };
        let Some(bounds) = self.bounds.borrow().get(press.widget).copied() else { return };
        let Some(widget) = self.widgets.iter().find(|widget| widget.factory() == press.widget).cloned() else { return };
        let bar = cx.entity().downgrade();
        let escape = cx.intercept_keystrokes(move |event, _, cx| {
            if event.keystroke.key == "escape" {
                _ = bar.update(cx, |bar, cx| bar.end_drag(cx));
                cx.stop_propagation();
            }
        });
        self.drag = Some(Drag {
            widget: press.widget,
            size: bounds.size,
            grab: press.at - bounds.origin,
            image: DragImage::new(widget, bounds, window, cx),
            index: usize::MAX,
            _escape: escape,
        });
        cx.notify();
    }

    fn relocate(&mut self, pointer: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        let image = Bounds::new(pointer - drag.grab, drag.size);
        drag.image.update(cx, |drawn, cx| drawn.place(image, window, cx));
        let bounds = self.bounds.borrow();
        let middle = |widget: &str| bounds.get(widget).map(|bounds| f32::from(bounds.center().x));
        let index = drop_index(&self.others(drag.widget, cx), f32::from(image.center().x), middle);
        drop(bounds);
        let has_window = drag.image.read(cx).popup.is_some();
        if let Some(drag) = &mut self.drag
            && (drag.index != index || !has_window)
        {
            drag.index = index;
            cx.notify();
        }
    }

    /// `processDragFinish`.
    pub(super) fn mouse_released(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left || self.press.is_none() {
            return;
        }
        if let Some(drag) = &self.drag
            && UiSettings::may_drag(window, cx)
        {
            let (widget, index) = (drag.widget, drag.index);
            let current = self.registered(cx);
            self.order.move_to(widget, index, &current);
            crate::workbench::keep_widget_order(&self.order, cx);
        }
        self.end_drag(cx);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        self.press = None;
        if self.drag.take().is_some() {
            cx.notify();
        }
    }

    /// The factories that are turned on, in this status bar's order (`buildSortedRightWidgets`).
    pub(super) fn registered(&self, cx: &App) -> Vec<&'static str> {
        let mut widgets = crate::workbench::widgets_on(cx);
        self.order.apply(&mut widgets);
        widgets
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_widget_lands_before_the_first_one_whose_middle_it_has_not_passed() {
        let others = ["Position", "LineSeparator", "InsertOverwrite", "Indent"];
        let middle = |widget: &str| match widget {
            "Position" => Some(20.),
            "LineSeparator" => Some(50.),
            "Indent" => Some(100.),
            _ => None,
        };
        let at = |center| drop_index(&others, center, middle);
        assert_eq!([at(0.), at(20.), at(21.), at(50.), at(51.), at(100.), at(101.)], [0, 0, 1, 1, 3, 3, 4]);
    }
}
