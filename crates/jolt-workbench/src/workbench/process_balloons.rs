// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/PresentationModeProgressPanel.form
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/PresentationModeProgressPanel.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/PresentationModeProgressPanelVisibilityController.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/ProcessBalloon.kt
// - platform/util/ui/src/com/intellij/ui/TransparentPanel.java

//! The background tasks while there is no status bar to show them: pale panels over the editors, at their bottom right.

use std::time::Duration;

use gpui::{FontWeight, Task};
use jolt_settings::AppearanceOptions;
use jolt_ui::balloon::{self, BalloonStyle};
use jolt_ui::grid_layout_manager::{GridConstraints as C, GridLayoutManager, Item, Layout};
use jolt_ui::gui_form::bounds;
use jolt_ui::ide_scale::IdeScale;
use jolt_ui::progress_bar::{self, ProgressBar};
use jolt_ui::size_aware::with_allocation;
use jolt_ui::text_metrics::clip_string;
use jolt_ui::{FontMetrics, Insets, Size};

use super::*;
use crate::background_processes::{BackgroundProcesses, Process, ProcessId};
use crate::progress_panel::{ProgressPanel, cancel_icon};

/// How many show at once (`InfoAndProgressPanel`'s `ProcessBalloon(3)`).
const MAX_VISIBLE: usize = 3;
/// `VisibilityController`'s `debounce`.
const DEBOUNCE: Duration = Duration::from_millis(100);
/// `myRootPanel`'s preferred size, and its opacity.
const SIZE: Size = Size::new(250, 60);
const OPACITY: f32 = 0.5;
/// The width the form gives both labels, in the screen's pixels at any scale, and the size of their font.
const LABEL_WIDTH: i32 = 209;
const FONT_SIZE: Pixels = px(11.);
/// `BasicProgressBarUI.getMinimumSize`.
const MIN_BAR_WIDTH: i32 = 10;
/// The cancel button's icon, and what follows each button (`createButtonPanel`).
const ICON: i32 = 16;
const BUTTON_GAP: i32 = 2;
/// `recalculateLocation`: from the editors' right edge and bottom, or a notification's top, to the balloon's center,
/// and between two balloons.
const FROM_RIGHT: f32 = 150.;
const FROM_BOTTOM: f32 = 45.;
const GAP: f32 = 5.;

/// A task's balloon.
struct Shown {
    id: ProcessId,
    bar: Entity<ProgressBar>,
    visible: bool,
    /// What it changes to soon.
    change: Option<(bool, Task<()>)>,
}

/// `ProcessBalloon`.
pub(super) struct ProcessBalloons {
    processes: Entity<BackgroundProcesses>,
    panel: Entity<ProgressPanel>,
    notifications: Entity<NotificationBalloons>,
    /// Where the frame has the editors.
    islands: StripeBounds,
    /// `isBottomSideToolWindowsVisible`.
    pub(super) has_bottom_tool_window: bool,
    shown: Vec<Shown>,
}

/// `VisibilityData.isVisible`.
fn are_visible(is_popup_open: bool, cx: &App) -> bool {
    !is_popup_open && !frame_options::shows_status_bar(cx)
}

impl ProcessBalloons {
    pub fn new(
        processes: Entity<BackgroundProcesses>,
        panel: Entity<ProgressPanel>,
        notifications: Entity<NotificationBalloons>,
        islands: StripeBounds,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&processes, |this, _, cx| this.update(cx)).detach();
        cx.observe(&panel, |this, _, cx| this.update(cx)).detach();
        cx.observe(&notifications, |_, _, cx| cx.notify()).detach();
        cx.observe_global::<IdeScale>(Self::update).detach();
        cx.observe_global::<AppearanceOptions>(Self::update).detach();
        Self { processes, panel, notifications, islands, has_bottom_tool_window: false, shown: Vec::new() }
    }

    /// `addIndicator`, `removeIndicator` and `VisibilityController`.
    fn update(&mut self, cx: &mut Context<Self>) {
        let processes: Vec<_> = self.processes.read(cx).shown().take(MAX_VISIBLE).cloned().collect();
        let visible = are_visible(self.panel.read(cx).is_popup_open(cx), cx);
        self.shown.retain(|shown| processes.iter().any(|process| process.id == shown.id));
        for process in &processes {
            if !self.shown.iter().any(|shown| shown.id == process.id) {
                self.shown.push(Shown { id: process.id, bar: cx.new(|_| ProgressBar::default()), visible: false, change: None });
            }
        }
        for shown in &mut self.shown {
            let id = shown.id;
            if let Some(process) = processes.iter().find(|process| process.id == id) {
                shown.bar.update(cx, |bar, cx| bar.set_value(process.status.percent(), cx));
            }
            if shown.visible == visible {
                shown.change = None;
            } else if shown.change.as_ref().is_none_or(|(to, _)| *to != visible) {
                let task = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DEBOUNCE).await;
                    this.update(cx, |this, cx| {
                        if let Some(shown) = this.shown.iter_mut().find(|shown| shown.id == id) {
                            shown.visible = visible;
                            shown.change = None;
                            cx.notify();
                        }
                    })
                    .ok();
                });
                shown.change = Some((visible, task));
            }
        }
        cx.notify();
    }

    /// The balloons over the editors at `editors` in a frame of the size `frame`.
    fn balloons(
        &self,
        editors: gpui::Bounds<Pixels>,
        frame: gpui::Size<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let style = BalloonStyle {
            fill: gpui::transparent_black(),
            border: gpui::transparent_black(),
            arc: 0.,
            insets: (0., 0., 0., 0.),
            shadow: 0.,
            callout_shift: 0.,
            ..BalloonStyle::tooltip(theme)
        };
        let content = (SIZE.width as f32, SIZE.height as f32);
        let above_notification = self.notifications.read(cx).top().filter(|_| !self.has_bottom_tool_window);
        let y = above_notification.unwrap_or(editors.bottom()) - px(FROM_BOTTOM);
        let processes: Vec<_> = self.processes.read(cx).shown().take(MAX_VISIBLE).cloned().collect();
        let count = self.shown.len();
        let balloon = |(index, shown): (usize, &Shown)| {
            let process = processes.iter().find(|process| process.id == shown.id).filter(|_| shown.visible)?;
            let above = (content.1 + GAP) * (count - index - 1) as f32;
            let point = (f32::from(editors.right()) - FROM_RIGHT, f32::from(y) - above);
            let at = balloon::place_without_pointer(&style, content, point, (frame.width.into(), frame.height.into()));
            let panel = self.panel(process, &shown.bar, window, cx).absolute().left(px(at.x)).top(px(at.y));
            // `setBlockClicksThroughBalloon`.
            Some(panel.occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).into_any_element())
        };
        self.shown.iter().enumerate().filter_map(balloon).collect()
    }

    /// `PresentationModeProgressPanel`. The form is laid out in the screen's pixels, since the gaps and the labels' width
    /// don't follow the UI's scale.
    fn panel(&self, process: &Process, bar: &Entity<ProgressBar>, window: &Window, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, FONT_SIZE, FontWeight::NORMAL, cx);
        let scaled = |value: i32| (value as f32 * factor()).round() as i32;
        let unscaled = |value: i32| px(value as f32 / factor());
        let layout = form(scaled(metrics.height), scaled);
        let place = |index: usize| {
            let at = bounds(&layout, index).unwrap_or_default();
            div().absolute().left(unscaled(at.x)).top(unscaled(at.y)).w(unscaled(at.width)).h(unscaled(at.height))
        };

        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let text = |index: usize, text: &str| {
            let text = clip_string(text, unscaled(LABEL_WIDTH).into(), &font, FONT_SIZE, window);
            let baseline = metrics.label_baseline(0, metrics.height);
            place(index)
                .child(div().mt(metrics.top_for_baseline(baseline)).line_height(metrics.line_height()).whitespace_nowrap().child(text))
        };
        // The button is centered in its panel (`GridBagLayout`); it doesn't show while the task stops.
        let cancel = process.cancellable().then(|| {
            let (id, group) = (process.id, "process-balloon-cancel");
            let click = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.processes.update(cx, |processes, cx| processes.cancel(id, cx));
            });
            let button = div().id(("process-balloon-cancel", id.number())).group(group).size(px(ICON as f32)).on_click(click);
            let gap = px(BUTTON_GAP as f32);
            place(CANCEL).flex().items_center().justify_center().pr(gap).child(button.flex_none().child(cancel_icon(group)))
        });
        div()
            .w(px(SIZE.width as f32))
            .h(px(SIZE.height as f32))
            .opacity(OPACITY)
            .font(font.clone())
            .text_size(FONT_SIZE)
            .text_color(jolt_ui::hsla(theme.editor_scheme().default_foreground()))
            .child(text(TEXT, &process.status.text))
            .child(place(BAR).child(bar.clone()))
            .children(cancel)
            .child(text(DETAILS, &process.status.details))
    }
}

/// The form's components, in the order of [`form`]'s items.
const TEXT: usize = 0;
const BAR: usize = 1;
const CANCEL: usize = 2;
const DETAILS: usize = 3;

/// The form with labels `label_height` high, at the scale that `scaled` applies.
fn form(label_height: i32, scaled: impl Fn(i32) -> i32) -> Layout {
    let label_size = Size::new(LABEL_WIDTH, label_height);
    let label = |row| {
        Item::new(C::new(row, 0, 1, 1, C::ANCHOR_WEST, C::FILL_NONE, C::SIZEPOLICY_FIXED, C::SIZEPOLICY_FIXED), label_size, label_size)
    };
    let (shrink, shrink_grow) = (C::SIZEPOLICY_CAN_SHRINK, C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_CAN_GROW);
    let size = Size::new(scaled(SIZE.width), scaled(SIZE.height));
    let bar_height = scaled(progress_bar::HEIGHT as i32);
    let button = Size::new(scaled(ICON) + scaled(BUTTON_GAP), scaled(ICON));
    let items = [
        label(0),
        Item::new(
            C::new(1, 0, 1, 1, C::ANCHOR_WEST, C::FILL_NONE, shrink | C::SIZEPOLICY_WANT_GROW, C::SIZEPOLICY_FIXED),
            Size::new(MIN_BAR_WIDTH, bar_height),
            Size::new(size.width, bar_height),
        ),
        Item::new(C::new(1, 1, 1, 1, C::ANCHOR_CENTER, C::FILL_BOTH, shrink_grow, shrink_grow), button, button),
        label(2),
        Item::spacer(C::new(3, 1, 1, 1, C::ANCHOR_CENTER, C::FILL_VERTICAL, shrink, C::SIZEPOLICY_WANT_GROW)),
    ];
    GridLayoutManager::with_margin_and_gaps(4, 2, Insets::all(0), -1, -1).layout(&items, Insets::all(0), size)
}

impl Render for ProcessBalloons {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let area = div().absolute().top_0().left_0().size_full();
        if !self.shown.iter().any(|shown| shown.visible) {
            return area;
        }
        // After the editors and the notifications have got their places in this frame.
        let (this, islands) = (cx.entity(), self.islands.clone());
        area.child(with_allocation(move |frame, window, cx| {
            let editors = stripe_drag::editors_component(&islands, cx.theme()).unwrap_or(frame);
            let balloons = this.update(cx, |this, cx| this.balloons(editors, frame.size, window, cx));
            div().size_full().children(balloons)
        }))
    }
}
