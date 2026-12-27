// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/InfoAndProgressPanel.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/ProgressComponent.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/TextPanel.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/WidgetEffectRenderer.kt

//! The background task the status bar shows (`InlineProgressPanel`): its text, a bar and a button
//! that cancels it, and how many others there are. A narrow window has only room for a spinner. A
//! click shows all tasks in the Processes popup.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, SharedString, StatefulInteractiveElement as _, Styled, Window, div, px,
};
use jolt_ui::current_theme::status_bar;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::progress_bar::{self, ProgressBar};
use jolt_ui::spinning_icon::SpinningIcon;
use jolt_ui::text_metrics::{clip_string, java_string_width};
use jolt_ui::{ActiveTheme, FontMetrics, Insets, icon};

use crate::background_processes::{BackgroundProcesses, Process, ProcessId};
use crate::bar_focus::Stop;
use crate::process_popup::ProcessPopup;
use crate::status_bar::focus_ring;

/// `InfoAndProgressPanelImpl`'s border around the panel.
const LEFT: f32 = 40.;
const RIGHT: f32 = 4.;
/// `JBUI.CurrentTheme.StatusBar.Widget.border()` in the New UI.
const INSETS: Insets = Insets::new(6, 8, 6, 8);
/// What the panel takes of the status bar while no task runs.
pub(crate) const IDLE_WIDTH: f32 = LEFT + (INSETS.left + INSETS.right) as f32 + RIGHT;
/// The bar and the space at its sides (`wrapProgress`, `createCompactTextAndProgress`).
const BAR_WIDTH: f32 = 104.;
const BAR_LEFT: f32 = 8.;
const BAR_RIGHT: f32 = 4.;
/// The gap before the buttons (`BorderLayout(2, 0)`), and the one after each (`createButtonPanel`).
const BUTTON_GAP: f32 = 2.;
const ICON: f32 = 16.;
/// `CounterLabel`'s text panel's border.
const COUNTER_LEFT: f32 = 4.;
/// The corner arc of a hovered widget (`WidgetEffectRenderer.paintHover`).
const HOVER_ARC: f32 = 4.;
const GROUP: &str = "progress-panel";
/// How far past the button the ring of its focus goes around (`StatusBarProgressButton.getWidgetEffectBounds`).
const CANCEL_RING: i32 = 3;
/// `AllIcons.Process.Stop`.
const STOP: &str = "expui/progress/stop.svg";
const CANCEL_GROUP: &str = "progress-cancel";

pub(crate) struct ProgressPanel {
    processes: Entity<BackgroundProcesses>,
    bar: Entity<ProgressBar>,
    spinner: Entity<SpinningIcon>,
    popup: Entity<ProcessPopup>,
    focus: FocusHandle,
    /// The focus of its cancel button, and whether there is room for the button.
    cancel_focus: FocusHandle,
    cancel_shows: Cell<bool>,
}

/// The font and what it measures.
struct Text {
    font: gpui::Font,
    size: Pixels,
    metrics: FontMetrics,
}

impl Text {
    fn new(cx: &App) -> Self {
        let theme = cx.theme();
        let size = theme.ui_font_size + px(theme.int("StatusBar.fontSizeOffset", 0) as f32);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        Self { font: jolt_ui::fonts::ui_font(&theme.ui_font_family), size, metrics }
    }

    fn width(&self, text: &str, window: &Window) -> f32 {
        java_string_width(text, &self.font, self.size, window).into()
    }

    /// `CounterLabel.getPreferredSize`: room for any count of as many digits.
    fn counter_width(&self, count: usize, window: &Window) -> f32 {
        let texts = match count {
            0..=9 => 0..=9,
            10..=99 => 10..=99,
            100..=999 => 100..=999,
            _ => count..=count,
        };
        COUNTER_LEFT + texts.map(|count| self.width(&format!("+{count}"), window)).fold(0., f32::max)
    }
}

/// `CounterLabel.refreshPanelText`, for a count of shown tasks, one of them beside it.
fn counter_text(count: usize) -> String {
    if count > 1 { format!("+{}", count - 1) } else { String::new() }
}

/// What `InlineProgressPanel` shows in its width.
#[derive(Debug, PartialEq)]
enum Shape {
    /// The task, this wide, its left edge this far from the insets.
    Task {
        x: f32,
        width: f32,
    },
    Spinner,
}

/// `layoutContainer`, for `width` between the insets.
fn shape(width: f32, task: f32, text: f32, counter: f32) -> Shape {
    let bars = 2. * progress_bar::PREFERRED_WIDTH;
    if task + counter <= width {
        Shape::Task { x: width - counter - task, width: task }
    } else if width > bars && text > bars {
        // The task gets the whole width, though the counter needs some, so its start is cut off.
        Shape::Task { x: -counter, width }
    } else {
        Shape::Spinner
    }
}

impl ProgressPanel {
    pub fn new(processes: Entity<BackgroundProcesses>, root: std::path::PathBuf, cx: &mut Context<Self>) -> Self {
        let popup = cx.new(|cx| ProcessPopup::new(processes.clone(), root, cx));
        cx.observe(&processes, |this, _, cx| {
            this.update_bar(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&popup, |_, _, cx| cx.notify()).detach();
        // The popup goes with its frame.
        cx.on_release(|this, cx| this.popup.update(cx, |popup, cx| popup.hide(cx))).detach();
        Self {
            processes,
            bar: cx.new(|_| ProgressBar::default()),
            spinner: cx.new(|_| SpinningIcon::default()),
            popup,
            focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            cancel_shows: Cell::new(false),
        }
    }

    /// What takes the focus in it (`InlineProgressPanel.getFocusableComponents`): itself, whose key opens the popup, and the button of
    /// the task it shows.
    pub fn stops(panel: &Entity<Self>, cx: &App) -> Vec<Stop> {
        let this = panel.read(cx);
        let Some(process) = this.shown(cx) else { return Vec::new() };
        let toggles = panel.downgrade();
        let press = Rc::new(move |window: &mut Window, cx: &mut App| {
            _ = toggles.update(cx, |this, cx| this.toggle_popup(window, cx));
        });
        let mut stops = vec![Stop { focus: this.focus.clone(), is_enabled: true, press: Some(press), has_arrow: false }];
        if process.has_cancel() && this.cancel_shows.get() {
            let (cancels, id) = (panel.downgrade(), process.id);
            let press = Rc::new(move |_: &mut Window, cx: &mut App| {
                _ = cancels.update(cx, |this, cx| this.cancel(id, cx));
            });
            stops.push(Stop { focus: this.cancel_focus.clone(), is_enabled: true, press: Some(press), has_arrow: false });
        }
        stops
    }

    fn update_bar(&mut self, cx: &mut Context<Self>) {
        let value = self.shown(cx).and_then(|process| process.status.percent());
        self.bar.update(cx, |bar, cx| bar.set_value(value, cx));
    }

    /// The task it shows (`setInlineProgressByWeight`): the first, as all weigh the same.
    fn shown(&self, cx: &App) -> Option<Process> {
        self.processes.read(cx).shown().next().cloned()
    }

    pub fn toggle_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup.update(cx, |popup, cx| popup.toggle(window, cx));
    }

    pub fn is_popup_open(&self, cx: &App) -> bool {
        self.popup.read(cx).is_open()
    }

    /// The panel for a status bar `height` tall that has `available` for it and the navigation
    /// bar, and the width it takes (`InlineLayout`). None without a task.
    pub fn build(&mut self, available: f32, height: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<(f32, AnyElement)> {
        let process = self.shown(cx)?;
        let count = self.processes.read(cx).shown().count();
        let text = Text::new(cx);
        let link = self.popup.read(cx).is_open().then(|| -> SharedString {
            jolt_ui::popup_menu::ActionTexts::message("messages.IdeBundle", "link.hide.processes", &[&count.to_string()], cx)
                .unwrap_or_default()
                .to_string()
                .into()
        });
        let others = if link.is_some() { count } else { count - 1 };
        let counter = text.counter_width(others, window);
        let label = compact_text(&process, cx);
        let label_width = text.width(&label, window);
        let button = if process.has_cancel() { ICON + BUTTON_GAP } else { 0. };
        let task = label_width + BAR_LEFT + BAR_WIDTH + BAR_RIGHT + BUTTON_GAP + button;
        let content = link.as_ref().map_or(task, |link| text.width(link, window)) + counter;
        let insets = (INSETS.left + INSETS.right) as f32;
        let preferred = LEFT + insets + content + RIGHT;
        let total = preferred.min(available);
        let width = total - LEFT - RIGHT - insets;

        let hover_insets = crate::status_bar::hover_insets(cx.theme());
        let hover_background = status_bar::widget_hover_background(cx.theme());
        let counter_shown = if link.is_some() { String::new() } else { counter_text(count) };
        // `getWidthAdditionForAlignmemt`: the hover doesn't cover the room the count leaves.
        let unused = counter - COUNTER_LEFT - text.width(&counter_shown, window);
        let hover = div()
            .absolute()
            .top(px(hover_insets.top as f32))
            .bottom(px(hover_insets.bottom as f32))
            .left(px(hover_insets.left as f32))
            .right(px(hover_insets.right as f32 + unused))
            .rounded(px(HOVER_ARC / 2.))
            .invisible()
            .group_hover(GROUP, move |style| style.visible().bg(hover_background));
        let ring_insets = Insets { right: hover_insets.right + unused.round() as i32, ..hover_insets };
        let ring = focus_ring(&self.focus, ring_insets, window, cx);
        self.cancel_shows.set(false);
        let panel = div()
            .id(GROUP)
            .track_focus(&self.focus)
            // `isRequestFocusEnabled`: a click leaves the focus where it is.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .group(GROUP)
            .absolute()
            .left(px(LEFT))
            .top_0()
            .w(px((total - LEFT - RIGHT).max(0.)))
            .h(px(height))
            .overflow_hidden()
            .text_color(status_bar::widget_foreground(cx.theme()))
            .child(hover);
        // The parts lie between the panel's side insets.
        let left = INSETS.left as f32;
        let at = |x: f32, width: f32| div().absolute().top_0().h(px(height)).left(px(left + x)).w(px(width));
        let panel = if let Some(link) = link {
            let link_width = text.width(&link, window);
            let hide = at(width - counter - link_width, link_width)
                .id("progress-hide")
                .on_click(cx.listener(|this, _, window, cx| this.toggle_popup(window, cx)))
                .child(line(link, height, &text.metrics));
            panel.child(hide)
        } else {
            let tooltip = tooltip(&process, cx);
            let hover_foreground = status_bar::widget_hover_foreground(cx.theme());
            let panel = match shape(width, task, label_width, counter) {
                Shape::Task { x, width } => {
                    let area = at(x, width).id("progress-task");
                    let content = self.task(&process, &label, label_width, width - (task - label_width), height, &text, window, cx);
                    let id = process.id;
                    let area = HelpTooltip::new(tooltip.clone())
                        .install_on(area, "progress-task", window, cx)
                        .group_hover(GROUP, move |style| style.text_color(hover_foreground))
                        .on_any_mouse_down(cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            if jolt_ui::press::is_close_press(event) {
                                this.cancel(id, cx);
                            } else if event.button == MouseButton::Left {
                                this.toggle_popup(window, cx);
                            }
                        }))
                        .child(content);
                    panel.child(area)
                }
                Shape::Spinner => {
                    let area = at(width - counter - ICON, ICON).id("progress-spinner").flex().items_center();
                    let area = HelpTooltip::new(tooltip.clone())
                        .install_on(area, "progress-spinner", window, cx)
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.toggle_popup(window, cx)))
                        .child(self.spinner.clone());
                    panel.child(area)
                }
            };
            let count = at(width - counter, counter).id("progress-count").pl(px(COUNTER_LEFT));
            let count = HelpTooltip::new(tooltip)
                .install_on(count, "progress-count", window, cx)
                .group_hover(GROUP, move |style| style.text_color(hover_foreground))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_popup(window, cx)))
                .child(line(counter_shown, height, &text.metrics));
            panel.child(count)
        };
        let panel = panel.children(ring);
        Some((total, div().relative().flex_none().w(px(total)).h(px(height)).child(panel).into_any_element()))
    }

    /// The compact `ProgressComponent`, whose text has `room`.
    #[allow(clippy::too_many_arguments)]
    fn task(
        &self,
        process: &Process,
        label: &str,
        label_width: f32,
        room: f32,
        height: f32,
        text: &Text,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let label = if label_width > room { clip_string(label, room, &text.font, text.size, window) } else { label.to_owned() };
        let id = process.id;
        let row = div()
            .size_full()
            .flex()
            .child(div().w(px(room)).flex_none().overflow_hidden().child(line(label, height, &text.metrics)))
            .child(
                div()
                    .flex_none()
                    .w(px(BAR_LEFT + BAR_WIDTH + BAR_RIGHT))
                    .pl(px(BAR_LEFT))
                    .pr(px(BAR_RIGHT))
                    // `DarculaProgressBarUI` centers it in the content's height, rounded down.
                    .pt(px(INSETS.top as f32 + ((height - (INSETS.top + INSETS.bottom) as f32 - progress_bar::HEIGHT) / 2.).floor()))
                    .child(self.bar.clone()),
            );
        if !process.has_cancel() {
            return row;
        }
        self.cancel_shows.set(true);
        let around = Insets::new(-CANCEL_RING, -CANCEL_RING, -CANCEL_RING, -CANCEL_RING);
        let ring = focus_ring(&self.cancel_focus, around, window, cx);
        let is_focused = ring.is_some();
        let button = div()
            .id("progress-cancel")
            .track_focus(&self.cancel_focus)
            .relative()
            .children(ring)
            .ml(px(BUTTON_GAP))
            .flex_none()
            .size(px(ICON))
            .mt(px(((height - ICON) / 2.).floor()));
        // While the task stops, the button keeps its place (`setPainting`).
        row.child(if process.cancellable() {
            button
                .group(CANCEL_GROUP)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // The status bar has the keys.
                .on_click(cx.listener(move |this, event, _, cx| {
                    if !matches!(event, gpui::ClickEvent::Keyboard(_)) {
                        this.cancel(id, cx)
                    }
                }))
                // `StatusBarProgressButton.shouldPaintHover`: the focused one doesn't light up.
                .child(if is_focused { icon(STOP).into_any_element() } else { cancel_icon(CANCEL_GROUP).into_any_element() })
        } else {
            button
        })
    }

    fn cancel(&mut self, id: ProcessId, cx: &mut Context<Self>) {
        self.processes.update(cx, |processes, cx| processes.cancel(id, cx));
    }

    /// What it shows, for the debug port.
    pub fn describe(&self, cx: &App) -> String {
        let processes = self.processes.read(cx).shown().map(|process| {
            let status = &process.status;
            let percent = status.percent().map(|percent| format!(" {percent}%")).unwrap_or_default();
            format!("{} | {} | {}{percent}", process.title, status.text, status.details)
        });
        processes.collect::<Vec<_>>().join("\n")
    }
}

/// `AllIcons.Process.Stop`, or `StopHovered` while the pointer is over the button.
pub(crate) fn cancel_icon(group: &'static str) -> impl IntoElement {
    div().relative().size(px(ICON)).child(div().absolute().inset_0().group_hover(group, |style| style.invisible()).child(icon(STOP))).child(
        div().absolute().inset_0().invisible().group_hover(group, |style| style.visible()).child(icon("expui/progress/stopHovered.svg")),
    )
}

/// `updateProgressNow`: the text, or the title without one.
fn compact_text(process: &Process, cx: &App) -> SharedString {
    let text = if process.status.text.is_empty() { &process.title } else { &process.status.text };
    if process.stopping { stopping(text, cx) } else { text.clone() }
}

pub(crate) fn stopping(text: &str, cx: &App) -> SharedString {
    jolt_ui::popup_menu::ActionTexts::message("messages.IdeBundle", "progress.text.stopping", &[text], cx)
        .unwrap_or_default()
        .to_string()
        .into()
}

/// `computeTooltipText`.
fn tooltip(process: &Process, cx: &App) -> String {
    let click = jolt_ui::popup_menu::ActionTexts::message("messages.IdeBundle", "progress.text.clickToViewProgressWindow", &[], cx);
    format!("{}. {}", process.title, click.unwrap_or_default())
}

/// A line of text centered in the status bar as `TextPanel` centers it in its own height.
fn line(text: impl Into<SharedString>, height: f32, metrics: &FontMetrics) -> Div {
    let own = metrics.height;
    let top = (height as i32 + INSETS.top - INSETS.bottom) / 2 - own / 2;
    div()
        .whitespace_nowrap()
        .mt(metrics.top_for_baseline(top + metrics.string_y(own)))
        .line_height(metrics.line_height())
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_panels_shorten_the_task_or_hide_it() {
        assert_eq!(shape(191., 170., 52., 21.), Shape::Task { x: 0., width: 170. });
        assert_eq!(shape(190., 170., 52., 21.), Shape::Spinner);
        assert_eq!(shape(400., 500., 382., 21.), Shape::Task { x: -21., width: 400. });
        assert_eq!(shape(292., 500., 382., 21.), Shape::Spinner);
    }

    #[test]
    fn the_count_leaves_out_the_task_beside_it() {
        assert_eq!(counter_text(1), "");
        assert_eq!(counter_text(3), "+2");
    }
}
