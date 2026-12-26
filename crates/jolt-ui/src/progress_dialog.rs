// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/progress/util/ProgressDialogUI.kt
// - platform/platform-impl/src/com/intellij/openapi/progress/util/ProgressDialogWrapper.kt
// - platform/platform-impl/src/com/intellij/openapi/ui/impl/GlassPaneDialogWrapperPeer.java
// - platform/platform-impl/src/com/intellij/openapi/ui/impl/ShadowBorderPainter.java

//! What a window shows over its content while something has to end before it can be used again (`ProgressDialogUI` in a
//! `GlassPaneDialogWrapperPeer`): a panel with a title, what is being done, a progress bar and a Cancel button. The title
//! moves it.

use std::path::MAIN_SEPARATOR;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Pixels, Point, Render, SharedString, Styled as _, Subscription, Window, canvas, div, point, px, rgba,
};

use crate::button::{self, Button};
use crate::fonts::{small_font_size, ui_font};
use crate::grid_layout_manager::{GridConstraints as C, GridLayoutManager, GridPanel, Item, Layout};
use crate::gui_form::{GridForm, bounds, colored_label, nested_bounds, place};
use crate::progress_bar::{self, ProgressBar};
use crate::shadow::Shadow;
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics, Insets, Size};

/// `ProgressUIUtil.DEFAULT_PROGRESS_DELAY_MILLIS`: how long something may take before this shows.
const DELAY: std::time::Duration = std::time::Duration::from_millis(300);
/// `JBUI.CurrentTheme.Popup.headerHeight(false)`.
const TITLE_HEIGHT: i32 = 24;
/// `progressPanel`'s preferred width.
const WIDTH: i32 = if cfg!(target_os = "macos") { 350 } else { 450 };
/// `fitTextToLabel` avoids "super long strings".
const LONGEST_TEXT: usize = 500;
/// CommonBundle `button.cancel`.
const CANCEL_TEXT: &str = "Cancel";

/// The form's items, and those of the panel under the title and of its left half.
const TITLE: usize = 0;
const BODY: usize = 1;
const PROGRESS: usize = 0;
const CANCEL: usize = 1;
const TEXT: usize = 0;
const BAR: usize = 2;
const DETAILS: usize = 3;

pub struct ProgressDialog {
    title: SharedString,
    text: SharedString,
    details: SharedString,
    bar: Entity<ProgressBar>,
    focus: FocusHandle,
    /// What cancelling does; none once it is done.
    cancel: Option<Box<dyn FnOnce(&mut App)>>,
    /// Where the panel's top left corner is, with its shadow; none in the middle of the window.
    place: Option<Point<f32>>,
    /// While the title is dragged, the mouse in the panel.
    grip: Option<Point<f32>>,
    /// Whether it has taken long enough to show.
    shows: bool,
    /// What had the focus before.
    focused: Option<FocusHandle>,
    _keys: Subscription,
}

impl ProgressDialog {
    /// Blocks the input of `window` and all others for as long as it lives. The window has to draw it over its content, and
    /// to call [`Self::closed`] in the end.
    pub fn open(
        title: impl Into<SharedString>,
        cancel: impl FnOnce(&mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let this = cx.new(|cx| Self::new(title.into(), Box::new(cancel), window, cx));
        crate::dialog::enter_modal(window, &this, cx);
        this
    }

    /// Gives the focus back.
    pub fn closed(&self, window: &mut Window, cx: &mut App) {
        if let Some(focused) = self.focused.as_ref().filter(|_| self.focus.is_focused(window)) {
            window.focus(focused, cx);
        }
    }

    fn new(title: SharedString, cancel: Box<dyn FnOnce(&mut App)>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            this.update_in(cx, |this, window, cx| {
                (this.shows, this.focused) = (true, window.focused(cx));
                window.focus(&this.focus, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        // The window's other keys do nothing (`ModalityState`).
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != handle {
                return;
            }
            let key = &event.keystroke;
            if key.key == "escape" && !key.modifiers.modified() {
                this.update(cx, |this, cx| this.cancel(cx)).ok();
            } else if key.key == "space" && !key.modifiers.modified() {
                // The button's.
                return;
            }
            cx.stop_propagation();
        });
        Self {
            title,
            text: SharedString::default(),
            details: SharedString::default(),
            bar: cx.new(|_| ProgressBar::default()),
            focus: cx.focus_handle(),
            cancel: Some(cancel),
            place: None,
            grip: None,
            shows: false,
            focused: None,
            _keys: keys,
        }
    }

    /// `updateProgress`: how much is done, of 1, if that is known.
    pub fn update(
        &mut self,
        text: impl Into<SharedString>,
        details: impl Into<SharedString>,
        fraction: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        let (text, details) = (text.into(), details.into());
        if (&self.text, &self.details) != (&text, &details) {
            (self.text, self.details) = (text, details);
            cx.notify();
        }
        self.bar.update(cx, |bar, cx| bar.set_value(fraction.map(|fraction| (fraction * 100.) as i32), cx));
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.cancel.take() {
            cancel(cx);
            cx.notify();
        }
    }

    fn small_metrics(cx: &App) -> (Pixels, FontMetrics) {
        // `UIUtil.applyStyle(ComponentStyle.SMALL)`, on macOS only.
        let theme = cx.theme();
        let size = if cfg!(target_os = "macos") { small_font_size(theme.ui_font_size) } else { theme.ui_font_size };
        (size, FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx))
    }

    /// `gridConstraints`'s usual ones.
    fn constraints(row: usize, column: usize, columns: usize) -> C {
        let grows = C::SIZEPOLICY_CAN_GROW | C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_WANT_GROW;
        C::new(row, column, 1, columns, C::ANCHOR_CENTER, C::FILL_HORIZONTAL, grows, C::SIZEPOLICY_FIXED)
    }

    fn form(window: &Window, cx: &App) -> GridForm {
        let theme = cx.theme();
        let (_, small) = Self::small_metrics(cx);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let grid = |rows: usize, columns: usize| GridLayoutManager::with_margin_and_gaps(rows, columns, Insets::all(0), -1, -1);
        let space = f32::from(java_string_width(" ", &ui_font(&theme.ui_font_family), theme.ui_font_size, window)) as i32;
        // The labels' widths change nothing: the panel is wider, and they can be as narrow as there is room.
        let label = |constraints: C, height: i32| Item::new(constraints, Size::new(0, height), Size::new(0, height));
        let space = |row: usize| {
            let size = Size::new(space, metrics.height);
            Item::new(C::new(row, 1, 1, 1, C::ANCHOR_WEST, C::FILL_NONE, C::SIZEPOLICY_FIXED, C::SIZEPOLICY_FIXED), size, size)
        };
        let details = C { anchor: C::ANCHOR_NORTHWEST, ..Self::constraints(2, 0, 1) };
        let bar = Size::new(progress_bar::PREFERRED_WIDTH as i32, progress_bar::HEIGHT as i32);
        let progress = GridPanel {
            layout: grid(3, 2),
            insets: Insets::all(0),
            items: vec![
                label(Self::constraints(0, 0, 1), metrics.height),
                space(0),
                Item::new(Self::constraints(1, 0, 2), bar, bar),
                label(details, small.height),
                space(2),
            ],
        };
        let both = C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_CAN_GROW;
        let cancel = Size::new(Button::width(CANCEL_TEXT, window, cx) as i32, button::height(cx) as i32);
        let buttons = GridPanel {
            layout: grid(2, 1),
            insets: Insets::all(0),
            // The Background button is never there.
            items: vec![Item::new(C { h_size_policy: both, ..Self::constraints(0, 0, 1) }, cancel, cancel)],
        };
        let progress_constraints =
            C { v_size_policy: C::SIZEPOLICY_CAN_GROW, ..Self::constraints(0, 0, 1) }.with_preferred_size(Size::new(WIDTH, -1));
        let buttons_constraints =
            C { h_size_policy: C::SIZEPOLICY_CAN_SHRINK, v_size_policy: C::SIZEPOLICY_CAN_GROW, ..Self::constraints(0, 1, 1) };
        let body = GridPanel {
            layout: GridLayoutManager::with_margin_and_gaps(1, 2, Insets::new(6, 10, 10, 10), -1, -1),
            insets: Insets::all(0),
            items: vec![Item::grid(progress_constraints, progress), Item::grid(buttons_constraints, buttons)],
        };
        let title = Size::new(10, TITLE_HEIGHT);
        GridForm::new(
            2,
            1,
            vec![
                Item::new(Self::constraints(0, 0, 1), title, title),
                Item::grid(C::new(1, 0, 1, 1, C::ANCHOR_CENTER, C::FILL_BOTH, both, both), body),
            ],
        )
    }

    /// The bounds in the panel of an item of the panel under the title: of one in `panel`, its half.
    fn bounds_in(layout: &Layout, panel: usize, item: usize) -> Option<crate::gui_form::Rectangle> {
        let half = nested_bounds(layout, BODY, panel)?;
        let inner = bounds(layout.nested.get(BODY)?.as_ref()?.nested.get(panel)?.as_ref()?, item)?;
        Some(crate::gui_form::Rectangle { x: half.x + inner.x, y: half.y + inner.y, ..inner })
    }

    /// Moves the panel with the mouse (`WindowMoveListener` on the title).
    fn drag(&mut self, mouse: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(grip) = self.grip {
            self.place = Some(point(f32::from(mouse.x) - grip.x, f32::from(mouse.y) - grip.y));
            cx.notify();
        }
    }
}

/// `fitTextToLabel`: what fits of a path, without its first folders.
fn fitted(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> String {
    let length = text.chars().count();
    let mut text = match length > LONGEST_TEXT {
        // `StringUtil.last` with an ellipsis.
        true => "\u{2026}".to_owned() + &text.chars().skip(length - LONGEST_TEXT).collect::<String>(),
        false => text.to_owned(),
    };
    while measure(&text) > width {
        let Some((at, _)) = text.char_indices().skip(4).find(|(_, character)| *character == MAIN_SEPARATOR) else { break };
        text = format!("...{}", &text[at..]);
    }
    text
}

/// `MyDialog.setBounds`: where a panel can be in a window, along one side.
fn clamped(at: f32, size: f32, room: f32, before: i32, after: i32) -> f32 {
    let (least, room) = (before as f32, room - size - (before + after) as f32);
    if room < 0. { (room / 2.).trunc() } else { at.clamp(least, least + room) }
}

impl Render for ProgressDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `createTransparentPane` takes the mouse.
        let pane = div().absolute().inset_0().occlude().cursor_default();
        if !self.shows {
            return pane;
        }
        let form = Self::form(window, cx);
        // `PopupBorder.Factory.create(true, true)`, which shows on macOS only if the theme says so.
        let theme = cx.theme();
        let has_border = !cfg!(target_os = "macos") || theme.bool("Popup.paintBorder", false);
        let border = if has_border { 1. } else { 0. };
        let (popup_border, shadow) = (theme.color_or("Popup.borderColor", 0x43454A), Shadow::Ide);
        let insets = shadow.insets(theme);
        let size = form.preferred_size();
        let panel = size.map(|side| side + 2. * border);
        let whole = gpui::size(panel.width + (insets.left + insets.right) as f32, panel.height + (insets.top + insets.bottom) as f32);
        // `ShadowBorderPainter.createJava2dShadow`'s line around the panel: black with an alpha of 30.
        let around = shadow.paint(whole.width, whole.height, 0., Some(rgba(0x0000001E).into()), theme);
        let view = window.viewport_size().map(f32::from);
        // `getLocationInCenter`.
        let center = point(((view.width - whole.width) / 2.).trunc(), ((view.height - whole.height) / 2.).trunc());
        let place_in = |at: Point<f32>| {
            point(
                clamped(at.x, whole.width, view.width, insets.left, insets.right),
                clamped(at.y, whole.height, view.height, insets.top, insets.bottom),
            )
        };
        let at = place_in(self.place.unwrap_or(center));
        let layout = form.layout(size);
        let label_width = Self::bounds_in(&layout, PROGRESS, TEXT).map_or(0., |bounds| bounds.width as f32);
        let (font, usual_size) = (ui_font(&theme.ui_font_family), theme.ui_font_size);
        let (small_size, small) = Self::small_metrics(cx);
        let fit = |text: &str, size: Pixels| fitted(text, label_width, |text| f32::from(java_string_width(text, &font, size, window)));
        let (text, details) = (fit(&self.text, usual_size), fit(&self.details, small_size));
        let (background, header) =
            (theme.color_or("Popup.background", 0x2B2D30), theme.color_or("Popup.Header.activeBackground", 0xE6E6E6));
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let info = theme.color_or("Label.infoForeground", 0x6F737A);
        let metrics = FontMetrics::new(&theme.ui_font_family, usual_size, gpui::FontWeight::NORMAL, cx);
        let title = bounds(&layout, TITLE).map(|bounds| {
            let width = java_string_width(&self.title, &font, usual_size, window);
            let left = bounds.width / 2 - f32::from(width) as i32 / 2;
            let grip = cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                let mouse = event.position.map(f32::from);
                (this.place, this.grip) = (Some(at), Some(point(mouse.x - at.x, mouse.y - at.y)));
                cx.stop_propagation();
            });
            let text = div()
                .absolute()
                .left(px(left as f32))
                .top(metrics.top_for_baseline(metrics.label_baseline(0, bounds.height)))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(foreground)
                .child(self.title.clone());
            place(Some(bounds), div().relative().size_full().bg(header).child(text).on_mouse_down(MouseButton::Left, grip))
        });
        let details = Self::bounds_in(&layout, PROGRESS, DETAILS).and_then(|bounds| {
            let label = div()
                .relative()
                .size_full()
                .text_size(small_size)
                .text_color(info)
                .line_height(small.line_height())
                .whitespace_nowrap()
                .child(div().absolute().left_0().top(small.top_for_baseline(small.label_baseline(0, bounds.height))).child(details));
            place(Some(bounds), label)
        });
        let cancel = Button::new("progress-cancel", CANCEL_TEXT)
            .focus_handle(self.focus.clone())
            .enabled(self.cancel.is_some())
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)));
        let content = div()
            .absolute()
            .left(px(insets.left as f32 + border))
            .top(px(insets.top as f32 + border))
            .w(px(size.width))
            .h(px(size.height))
            .bg(background)
            .children(title.flatten())
            .children(colored_label(text, Self::bounds_in(&layout, PROGRESS, TEXT), foreground, cx))
            .children(place(Self::bounds_in(&layout, PROGRESS, BAR), self.bar.clone()))
            .children(details)
            .children(place(Self::bounds_in(&layout, CANCEL, 0), cancel));
        let frame = has_border.then(|| {
            let (left, top) = (px(insets.left as f32), px(insets.top as f32));
            div().absolute().left(left).top(top).w(px(panel.width)).h(px(panel.height)).border_1().border_color(popup_border)
        });
        let this = cx.weak_entity();
        // The mouse may leave the title, and the panel.
        let follow = canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let (moved, released) = (this.clone(), this);
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() && event.dragging() {
                        moved.update(cx, |this, cx| this.drag(event.position, cx)).ok();
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() {
                        released.update(cx, |this, _| this.grip = None).ok();
                    }
                });
            },
        );
        pane.child(follow).child(
            div()
                .absolute()
                .left(px(at.x))
                .top(px(at.y))
                .w(px(whole.width))
                .h(px(whole.height))
                .children(around)
                .children(frame)
                .child(content),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_path_loses_its_first_folders() {
        let length = |text: &str| text.chars().count() as f32;
        let path = ["some", "folders", "in", "it", "name.rs"].join(std::path::MAIN_SEPARATOR_STR);
        let short = ["...", "it", "name.rs"].join(std::path::MAIN_SEPARATOR_STR);
        assert_eq!(fitted(&path, 40., length), path);
        assert_eq!(fitted(&path, 16., length), short);
        assert_eq!(fitted("a-name-without-folders.rs", 5., length), "a-name-without-folders.rs");
    }

    #[test]
    fn the_panel_stays_in_the_window() {
        assert_eq!(clamped(-20., 100., 300., 16, 16), 16.);
        assert_eq!(clamped(500., 100., 300., 16, 16), 184.);
        assert_eq!(clamped(50., 100., 300., 16, 16), 50.);
        assert_eq!(clamped(50., 300., 300., 16, 16), -16.);
    }
}
