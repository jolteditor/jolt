// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/ProcessPopup.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/InfoAndProgressPanel.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/SeparatorDecorator.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/TasksFinishedDecorator.kt
// - platform/platform-api/src/com/intellij/openapi/ui/panel/ProgressPanelBuilder.java
// - platform/platform-api/src/com/intellij/ui/InplaceButton.java

//! The Processes popup: every background task with its bar, what it does now and a button that
//! cancels it.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled, Window, div, px,
};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::progress_bar::{self, ProgressBar};
use jolt_ui::scrollbar::Scrollbar;
use jolt_ui::text_metrics::{clip_string, java_string_width};
use jolt_ui::title_panel::TitlePanel;
use jolt_ui::window_mouse::WindowMouse;
use jolt_ui::{ActiveTheme, FontMetrics, icon, popup_window};

use crate::background_processes::{BackgroundProcesses, Process, ProcessId};
use crate::progress_panel::{cancel_icon, stopping};

/// `DIMENSION_SERVICE_KEY`.
const KEY: &str = "ProcessPopupWindow";
/// `POPUP_MIN_SIZE`, and the widest the popup opens (`calculateBounds`).
const MIN_WIDTH: f32 = 300.;
const MIN_HEIGHT: f32 = 100.;
const MAX_WIDTH: f32 = 500.;
/// The popup's distance from the frame's right edge and from the status bar.
const RIGHT_GAP: f32 = 20.;
const BOTTOM_GAP: f32 = 10.;
/// `myIndicatorPanel`'s border.
const TOP: f32 = 10.;
const BOTTOM: f32 = 18.;
/// `ProgressPanelBuilder.addToPanel`: the insets at the sides, the separator's, the bar's, and how
/// far the comments move up.
const SIDE: f32 = 13.;
const SEPARATOR_TOP: f32 = 14.;
const SEPARATOR_BOTTOM: f32 = 10.;
const BAR_INSET: f32 = 4.;
const COMMENT_UP: f32 = 1.;
/// The cancel button, and the insets at its top and left.
const BUTTON: f32 = 16.;
const BUTTON_TOP: f32 = 1.;
const BUTTON_LEFT: f32 = 10.;
/// How much smaller the comments are (`SystemInfo.isMac`).
const COMMENT_SMALLER: f32 = if cfg!(target_os = "macos") { 2. } else { 0. };
/// `TasksFinishedDecorator`'s border, and its label's gap after the icon.
const FINISHED_TOP: f32 = 8.;
const FINISHED_LEFT: f32 = 12.;
const FINISHED_GAP: f32 = 4.;
/// The title's button: the icon in a border of 4 (`setButtonComponent`), after an empty label
/// that is as wide as its icon gap.
const TITLE_BUTTON_ROOM: f32 = 4. + 4. + 16. + 4.;
const TITLE_BUTTON_RIGHT: f32 = 10. + 4.;

/// What the popup keeps for a process it shows.
struct Row {
    bar: Entity<ProgressBar>,
    /// The cancel button's.
    focus: FocusHandle,
    /// The line of details stays once there were some (`setText2`).
    details: bool,
}

pub(crate) struct ProcessPopup {
    processes: Entity<BackgroundProcesses>,
    root: PathBuf,
    rows: HashMap<ProcessId, Row>,
    /// The last task ended and none has started since.
    finished: bool,
    /// The popup closes with the last task (`shouldClosePopupAndOnProcessFinish`).
    closes_when_finished: bool,
    open: bool,
    window: Option<AnyWindowHandle>,
    frame: Option<AnyWindowHandle>,
    owned: Option<popup_window::Owned>,
    /// The cancel button under the pointer.
    hovered: Option<ProcessId>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
    mouse: Entity<WindowMouse>,
}

/// The fonts and what they measure.
struct Fonts {
    font: gpui::Font,
    size: Pixels,
    metrics: FontMetrics,
    comment_size: Pixels,
    comment: FontMetrics,
}

impl Fonts {
    fn new(cx: &App) -> Self {
        let theme = cx.theme();
        let (family, size) = (theme.ui_font_family.clone(), theme.ui_font_size);
        let comment_size = size - px(COMMENT_SMALLER);
        Self {
            font: jolt_ui::fonts::ui_font(&family),
            size,
            metrics: FontMetrics::new(&family, size, FontWeight::NORMAL, cx),
            comment_size,
            comment: FontMetrics::new(&family, comment_size, FontWeight::NORMAL, cx),
        }
    }

    /// The height of the bar's row: the bar's or the button's with its insets.
    fn bar_row() -> f32 {
        (BAR_INSET + progress_bar::HEIGHT + BAR_INSET).max(BUTTON_TOP + BUTTON)
    }

    fn row_height(&self, separator: bool, details: bool) -> f32 {
        let comment = self.comment.height as f32 - COMMENT_UP;
        let separator = if separator { SEPARATOR_TOP + 1. + SEPARATOR_BOTTOM } else { 0. };
        separator + self.metrics.height as f32 + Self::bar_row() + comment + if details { comment } else { 0. }
    }
}

fn message(key: &str, cx: &App) -> SharedString {
    ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_default().to_string().into()
}

/// `calculateBounds`: where the popup opens in a frame whose bounds are given, for a content of
/// `width` by `height`, under a title `title` high and over a status bar `status_bar` high.
fn place(frame: Bounds<f32>, (width, height): (f32, f32), empty: bool, title: f32, status_bar: f32) -> Bounds<f32> {
    let full = frame.size.height - title;
    let width = width.clamp(MIN_WIDTH, MAX_WIDTH);
    let limit = if empty { (frame.size.height / 4.).trunc() } else { full };
    let mut height = limit.min(height.max(MIN_HEIGHT));
    let x = frame.origin.x + frame.size.width - width - RIGHT_GAP;
    let mut y = frame.origin.y + frame.size.height - height;
    if height == full {
        height -= status_bar + BOTTOM_GAP;
    } else {
        y -= BOTTOM_GAP + status_bar;
    }
    Bounds::new(gpui::point(x, y - title), gpui::size(width, height + title))
}

impl ProcessPopup {
    pub fn new(processes: Entity<BackgroundProcesses>, root: PathBuf, cx: &mut Context<Self>) -> Self {
        cx.observe(&processes, |this, _, cx| this.processes_changed(cx)).detach();
        let scroll = ScrollHandle::new();
        let scrollbar = jolt_ui::scrollbar::for_handle(&scroll, cx);
        Self {
            processes,
            root,
            rows: HashMap::new(),
            finished: false,
            closes_when_finished: false,
            open: false,
            window: None,
            frame: None,
            owned: None,
            hovered: None,
            focus: cx.focus_handle(),
            scroll,
            scrollbar,
            mouse: cx.new(|_| WindowMouse::default()),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    fn processes_changed(&mut self, cx: &mut Context<Self>) {
        let shown: Vec<Process> = self.processes.read(cx).shown().cloned().collect();
        let had = !self.rows.is_empty();
        self.rows.retain(|id, _| shown.iter().any(|process| process.id == *id));
        for process in &shown {
            let row = self.rows.entry(process.id).or_insert_with(|| Row {
                bar: cx.new(|_| ProgressBar::default()),
                focus: cx.focus_handle(),
                details: false,
            });
            row.details |= !process.status.details.is_empty();
            row.bar.update(cx, |bar, cx| bar.set_value(process.status.percent(), cx));
        }
        if self.hovered.is_some_and(|id| !self.rows.contains_key(&id)) {
            self.hovered = None;
        }
        if !shown.is_empty() {
            self.finished = false;
        } else if had {
            self.finished = true;
            if self.closes_when_finished {
                self.hide(cx);
            }
        }
        cx.notify();
    }

    /// `isProcessWindowOpen`.
    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open { self.hide(cx) } else { self.show(window, cx) }
    }

    fn show(&mut self, frame: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.closes_when_finished = !self.rows.is_empty();
        self.frame = Some(frame.window_handle());
        self.owned = Some(popup_window::Owned::staying(frame));
        cx.notify();
        let title = TitlePanel::height(cx);
        let border = popup_window::default_content_border(cx);
        let (display, mut bounds) = match jolt_settings::window_state::restore(&self.root, KEY, frame, cx) {
            Some((display, bounds)) => (Some(display), bounds),
            None => {
                let status_bar = crate::status_bar::height(cx);
                let empty = self.rows.is_empty() && !self.finished;
                let mut bounds = place(frame.bounds().map(f32::from), self.preferred_size(frame, cx), empty, title, status_bar).map(px);
                // The popup's border is around its content.
                let inset = popup_window::border_inset(border);
                bounds.size = bounds.size + gpui::size(px(2. * inset), px(2. * inset));
                bounds.origin = popup_window::shown_at(bounds.origin, border);
                (frame.display(cx).map(|display| display.id()), bounds)
            }
        };
        bounds.size = bounds.size.max(&gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT)));
        let screen = display.and_then(|id| cx.find_display(id)).or_else(|| cx.primary_display()).map(|screen| screen.visible_bounds());
        if let Some(allowed) = popup_window::allowed_bounds_on(screen, frame, cx) {
            jolt_ui::help_tooltip::move_to_fit(&mut bounds, allowed);
        }
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
            display_id: display,
            titlebar: None,
            focus: true,
            kind: popup_window::kind(frame),
            is_movable: true,
            // The window manager resizes it on Linux (`window_mouse`).
            is_resizable: cfg!(target_os = "linux"),
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            window_min_size: Some(gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT))),
            ..Default::default()
        };
        let popup = cx.entity();
        let task = cx.open_window(options, move |window, cx| {
            // A heavyweight popup (`AbstractPopup.show`), showing the default border.
            popup_window::configure(window, popup_window::PopupCornerType::RoundedWindow, Some(popup_window::default_border(cx)), cx);
            // `setNormalWindowLevel(true)`.
            popup_window::normal_level(window);
            popup.update(cx, |_, cx| cx.observe_window_activation(window, |_, _, cx| cx.notify()).detach());
            let focus = popup.read(cx).focus.clone();
            window.focus(&focus, cx);
            popup
        });
        cx.spawn(async move |this, cx| {
            let Ok(window) = task.await else { return };
            let kept = this.update(cx, |this, _| {
                // It may have been hidden while it opened.
                let keep = this.open && this.window.is_none();
                if keep {
                    this.window = Some(window.into());
                }
                keep
            });
            if !kept.unwrap_or(false) {
                window.update(cx, |_, window, _| window.remove_window()).ok();
            }
        })
        .detach();
    }

    /// `hideProcessPopup`: closes the popup, remembering its place and size.
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.owned = None;
        self.hovered = None;
        let (window, frame, root) = (self.window.take(), self.frame.take(), self.root.clone());
        // The popup's own window may be handling the event that closes it.
        cx.defer(move |cx| {
            let Some(window) = window else { return };
            if let Some(frame) = frame {
                frame
                    .update(cx, |_, frame, cx| {
                        window.update(cx, |_, window, cx| jolt_settings::window_state::store(&root, KEY, window, frame, cx)).ok()
                    })
                    .ok();
            }
            window.update(cx, |_, window, _| window.remove_window()).ok();
        });
        cx.notify();
    }

    fn shown(&self, cx: &App) -> Vec<Process> {
        self.processes.read(cx).shown().filter(|process| self.rows.contains_key(&process.id)).cloned().collect()
    }

    /// The content's preferred size, without the title.
    fn preferred_size(&self, window: &Window, cx: &App) -> (f32, f32) {
        let fonts = Fonts::new(cx);
        let width = |text: &str, size| f32::from(java_string_width(text, &fonts.font, size, window));
        let processes = self.shown(cx);
        let mut widest = 0_f32;
        let mut height = TOP + BOTTOM;
        for (index, process) in processes.iter().enumerate() {
            let status = &process.status;
            let texts = width(&process.title, fonts.size)
                .max(width(&status.text, fonts.comment_size))
                .max(width(&status.details, fonts.comment_size));
            let column = (SIDE + texts + SIDE).max(SIDE + progress_bar::PREFERRED_WIDTH);
            widest = widest.max(column + BUTTON_LEFT + BUTTON + SIDE);
            height += fonts.row_height(index > 0, self.rows[&process.id].details);
        }
        if processes.is_empty() && self.finished {
            let text = width(&message("all.background.tasks.completed", cx), fonts.size);
            widest = 2. * FINISHED_LEFT + BUTTON + FINISHED_GAP + text;
            height += 2. * FINISHED_TOP + BUTTON.max(fonts.metrics.height as f32);
        }
        (widest, height)
    }

    fn cancel(&mut self, id: ProcessId, cx: &mut Context<Self>) {
        self.processes.update(cx, |processes, cx| processes.cancel(id, cx));
    }

    /// Escape hides the popup, Tab goes through the cancel buttons (`ProcessPopupFocusTraversalPolicy`)
    /// and Space presses one (`BaseButtonBehavior`).
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let backwards = modifiers.shift;
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        let processes = self.shown(cx);
        let focused = processes.iter().position(|process| self.rows[&process.id].focus.is_focused(window));
        match event.keystroke.key.as_str() {
            "escape" if !backwards => self.hide(cx),
            "tab" if !processes.is_empty() => {
                let last = processes.len() - 1;
                let next = match (focused, backwards) {
                    (None, false) => 0,
                    (None, true) => last,
                    (Some(index), false) => {
                        if index == last {
                            0
                        } else {
                            index + 1
                        }
                    }
                    (Some(index), true) => {
                        if index == 0 {
                            last
                        } else {
                            index - 1
                        }
                    }
                };
                window.focus(&self.rows[&processes[next].id].focus.clone(), cx);
                cx.notify();
            }
            "space" if !backwards => {
                if let Some(index) = focused {
                    self.cancel(processes[index].id, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// A task (`LabeledPanelImpl`), in a popup `width` wide.
    fn row(&self, process: &Process, separator: bool, width: f32, fonts: &Fonts, window: &Window, cx: &mut Context<Self>) -> Div {
        let row = &self.rows[&process.id];
        let id = process.id;
        let theme = cx.theme();
        // `CustomFrameDecorations.separatorForeground`.
        let line = jolt_ui::current_theme::window::separator(theme);
        // The labels' `UIUtil.getContextHelpForeground`; disabled ones while the task stops.
        let comment_color = if process.stopping {
            theme.color_or("Label.disabledForeground", 0x5A5D63)
        } else {
            theme.color_chain(&["Label.infoForeground", "Component.infoForeground"], 0x868A91)
        };
        let button_column = BUTTON_LEFT + BUTTON + SIDE;
        let room = width - button_column - 2. * SIDE;
        let label = |text: &str, size: Pixels, metrics: &FontMetrics| {
            let text = clip_string(text, room, &fonts.font, size, window);
            div().flex().flex_none().items_start().pl(px(SIDE)).h(px(metrics.height as f32)).text_size(size).whitespace_nowrap().child(
                div()
                    .mt(metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
                    .line_height(metrics.line_height())
                    .child(text),
            )
        };
        let title = if process.stopping { stopping(&process.title, cx) } else { process.title.clone() };
        // `setCommentText(cancelText, true)` as the pointer is over the button.
        let comment = if self.hovered == Some(id) && process.cancellable() {
            // `CommonBundle.getCancelButtonText`.
            "Cancel".into()
        } else {
            process.status.text.clone()
        };
        let bar_row = Fonts::bar_row();
        // The bar is centered between its insets, the button in the row's height.
        let bar_top = BAR_INSET + ((bar_row - 2. * BAR_INSET - progress_bar::HEIGHT) / 2.).floor();
        let button = div()
            .id(("process-cancel", process.id.number()))
            .group("process-cancel")
            .track_focus(&row.focus)
            .absolute()
            .top(px(BUTTON_TOP))
            .right(px(SIDE))
            .size(px(BUTTON))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hovered = Some(id);
                } else if this.hovered == Some(id) {
                    this.hovered = None;
                }
                cx.notify();
            }));
        let button = if process.cancellable() {
            button.on_click(cx.listener(move |this, _, _, cx| this.cancel(id, cx))).child(if row.focus.is_focused(window) {
                icon("expui/progress/stopHovered.svg").into_any_element()
            } else {
                cancel_icon("process-cancel").into_any_element()
            })
        } else {
            button
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .when(separator, |row| row.child(div().flex_none().mt(px(SEPARATOR_TOP)).mb(px(SEPARATOR_BOTTOM)).h(px(1.)).w_full().bg(line)))
            .child(label(&title, fonts.size, &fonts.metrics))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .h(px(bar_row))
                    .child(div().absolute().left(px(SIDE)).right(px(button_column)).top(px(bar_top)).child(row.bar.clone()))
                    .child(button),
            )
            .child(label(&comment, fonts.comment_size, &fonts.comment).mt(px(-COMMENT_UP)).text_color(comment_color))
            .when(row.details, |row| {
                row.child(label(&process.status.details, fonts.comment_size, &fonts.comment).mt(px(-COMMENT_UP)).text_color(comment_color))
            })
    }

    /// `createTasksFinishedLabel`.
    fn finished_label(&self, fonts: &Fonts, cx: &App) -> Div {
        let height = BUTTON.max(fonts.metrics.height as f32);
        let color = cx.theme().color_chain(&["Label.infoForeground", "Component.infoForeground"], 0x868A91);
        div()
            .flex()
            .flex_none()
            .items_start()
            .py(px(FINISHED_TOP))
            .px(px(FINISHED_LEFT))
            .text_color(color)
            .child(div().mt(px(((height - BUTTON) / 2.).floor())).child(icon("expui/status/success.svg")))
            .child(
                div()
                    .ml(px(FINISHED_GAP))
                    .whitespace_nowrap()
                    .mt(fonts.metrics.top_for_baseline(fonts.metrics.label_baseline(0, height as i32)))
                    .line_height(fonts.metrics.line_height())
                    .child(message("all.background.tasks.completed", cx)),
            )
    }

    /// The title, which moves the popup, with the button that hides it (`MinimizeButton`).
    fn title(&self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let height = TitlePanel::height(cx);
        let hide = div()
            .id("process-popup-hide")
            .absolute()
            .top(px(((height - BUTTON) / 2.).floor()))
            .right(px(TITLE_BUTTON_RIGHT))
            .size(px(BUTTON))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| this.hide(cx)))
            .child(icon("expui/general/hide.svg"));
        let hide = HelpTooltip::new(message("tooltip.hide", cx)).install_on(hide, "process-popup-hide", window, cx);
        let title = TitlePanel::new(message("progress.window.title", cx), true).active(window.is_window_active());
        div()
            .id("process-popup-title")
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(title.render(width - TITLE_BUTTON_ROOM, window, cx))
            .child(hide)
            .into_any_element()
    }
}

impl Render for ProcessPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fonts = Fonts::new(cx);
        let border = popup_window::default_content_border(cx);
        let inset = 2. * popup_window::border_inset(border);
        let size = window.viewport_size().map(|side| f32::from(side) - inset);
        let title = self.title(size.width, window, cx);
        let height = size.height - TitlePanel::height(cx);
        let processes = self.shown(cx);
        let rows: Vec<AnyElement> = if processes.is_empty() && self.finished {
            vec![self.finished_label(&fonts, cx).into_any_element()]
        } else {
            let row = |(index, process)| self.row(process, index > 0, size.width, &fonts, window, cx).into_any_element();
            processes.iter().enumerate().map(row).collect()
        };
        let empty = rows.is_empty().then(|| {
            let owner = gpui::size(size.width, height);
            jolt_ui::status_text::status_text(message("progress.window.empty.text", cx), owner, false, window, cx)
        });
        let content = div()
            .id("processes")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .child(div().flex().flex_col().pt(px(TOP)).pb(px(BOTTOM)).children(rows));
        let pane = jolt_ui::scrollbar::vertical_pane(content, &self.scroll, &self.scrollbar, cx).w_full().h(px(height)).children(empty);
        let theme = cx.theme();
        div()
            .key_context("ProcessPopup")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .relative()
            .size_full()
            .bg(theme.color_or("Popup.background", 0x26282C))
            .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
            .font(fonts.font.clone())
            .text_size(fonts.size)
            .child(popup_window::bordered(border, div().child(title).child(pane)))
            .child(jolt_ui::window_mouse::resize_zones(&self.mouse, gpui::size(MIN_WIDTH, MIN_HEIGHT)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, width: f32, height: f32) -> Bounds<f32> {
        Bounds::new(gpui::point(x, y), gpui::size(width, height))
    }

    #[test]
    fn opens_over_the_status_bars_right() {
        let frame = at(200., 66., 1400., 1000.);
        // What the reference shows for two tasks.
        assert_eq!(place(frame, (209., 173.), false, 39., 29.), at(1280., 815., 300., 212.));
        assert_eq!(place(frame, (900., 40.), false, 39., 29.), at(1080., 888., 500., 139.));
        // Too many for the frame: from its top down to the status bar.
        assert_eq!(place(frame, (209., 5000.), false, 39., 29.), at(1280., 66., 300., 961.));
    }

    #[test]
    fn an_empty_popup_takes_at_most_a_quarter_of_the_frame() {
        assert_eq!(place(at(0., 0., 800., 300.), (0., 28.), true, 39., 29.).size.height, 75. + 39.);
    }
}
