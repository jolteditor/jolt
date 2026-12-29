// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/notification/impl/NotificationsManagerImpl.java
// - platform/platform-impl/src/com/intellij/ui/BalloonLayoutConfiguration.java
// - platform/platform-impl/src/com/intellij/ui/NotificationBalloonRoundShadowBorderProvider.kt
// - platform/platform-impl/src/com/intellij/ui/NotificationBalloonActionProvider.java
// - platform/platform-impl/src/com/intellij/ui/ActionCenterBalloonLayout.kt
// - platform/platform-impl/src/com/intellij/ui/BalloonLayoutImpl.kt
// - platform/platform-impl/src/com/intellij/ui/BalloonImpl.java (fade-out timing)

//! Notification balloons (`NotificationsManagerImpl.createBalloon`), stacked at the bottom right
//! of the tool window pane (`ActionCenterBalloonLayout`): a card with a soft shadow holding the
//! type's icon, the title, the wrapped content and the actions (a suggestion's first as a
//! button, the rest as links), with close and "more" buttons at its top right while the mouse is
//! over it. There are three at most: older ones are folded into a line under the next of their kind, which tells how many they are. A balloon fades out ten seconds after the next input (`BalloonImpl`), the mouse over
//! it pausing that.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, DispatchPhase, Entity, EventEmitter, Hsla, InteractiveElement, IntoElement,
    MouseExitEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled, Window, canvas, div, point, px, rgba,
};

use crate::button::Button;
use crate::gradient_viewport::GradientEdges;
use crate::help_tooltip::HelpTooltip;
use crate::html::{self, HtmlStyle};
use crate::link_label::LinkLabel;
use crate::list_popup::{ListEntry, ListItem, ListPopup};
use crate::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuItem};
use crate::press::is_close_press;
use crate::scrollbar::{Scrollbar, vertical_pane};
use crate::selectable_text::{Selectable, SelectableKind};
use crate::shadow::{HiddenSide, Shadow, gradient_rect};
use crate::text_metrics::{centered, clip_string, java_string_width};
use crate::unported::Unported as _;
use crate::wrapped_text::{self, Run, WrappedText};
use crate::{ActiveTheme, FontMetrics, Theme};

/// `NotificationType`, which picks the icon (`NotificationsUtil.getIcon`, as the New UI maps
/// `General.BalloonInformation` and the others).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationType {
    Information,
    Warning,
    Error,
}

impl NotificationType {
    fn icon(self) -> &'static str {
        match self {
            Self::Information => "expui/status/info.svg",
            Self::Warning => "expui/status/warning.svg",
            Self::Error => "expui/status/error.svg",
        }
    }
}

/// An action of a notification, which a link or the button runs.
#[derive(Clone)]
pub struct NotificationAction {
    pub text: SharedString,
    pub run: Rc<dyn Fn(&mut Window, &mut App)>,
    /// `NotificationAction.createSimpleExpiring`: running it expires the notification.
    pub expire: bool,
    /// Shows but does nothing yet (the unported mark).
    pub unported: bool,
}

impl NotificationAction {
    /// `NotificationAction.createSimpleExpiring`.
    pub fn expiring(text: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { text: text.into(), run: Rc::new(run), expire: true, unported: false }
    }

    /// `NotificationAction.createSimple`: the notification stays.
    pub fn simple(text: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { text: text.into(), run: Rc::new(run), expire: false, unported: false }
    }

    /// An action that isn't ported: its link or button shows, marked, and does nothing.
    pub fn unported(text: impl Into<SharedString>) -> Self {
        Self { text: text.into(), run: Rc::new(|_, _| {}), expire: false, unported: true }
    }
}

/// Which notification it is, to expire it later (`Notification.expire`).
#[derive(Clone, Default)]
pub struct NotificationHandle(Rc<()>);

impl PartialEq for NotificationHandle {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl NotificationHandle {
    /// Whether nothing but this handle knows it any more.
    pub fn is_gone(&self) -> bool {
        Rc::strong_count(&self.0) == 1
    }
}

/// A notification (`Notification`) as its balloon shows it.
#[derive(Clone)]
pub struct Notification {
    pub handle: NotificationHandle,
    /// The group it belongs to (`getGroupId`), and the id that identifies it (`getDisplayId`):
    /// "Don't Show Again" suppresses this id, or the group's without one.
    pub group_id: SharedString,
    pub display_id: Option<SharedString>,
    pub kind: NotificationType,
    pub title: SharedString,
    /// The content, HTML: bold in `<b>`, a line break at `<br>` or a newline; raw text goes
    /// through [`escape_html`].
    pub content: SharedString,
    pub actions: Vec<NotificationAction>,
    /// The title and the text of the tooltip that a help icon after the actions has (`setContextHelpAction`).
    pub help: Option<(SharedString, SharedString)>,
    /// `isSuggestionType`: the first action shows as a button.
    pub suggestion: bool,
    /// Its group shows it as a `STICKY_BALLOON`, which stays far longer.
    pub sticky: bool,
}

impl Notification {
    pub fn new(
        group_id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        content: impl Into<SharedString>,
        kind: NotificationType,
    ) -> Self {
        Self {
            handle: NotificationHandle::default(),
            group_id: group_id.into(),
            display_id: None,
            kind,
            title: title.into(),
            content: content.into(),
            actions: Vec::new(),
            help: None,
            suggestion: false,
            sticky: false,
        }
    }

    /// The id "Don't Show Again" stores (`getDoNotAskId`).
    pub fn do_not_ask_id(&self) -> SharedString {
        self.display_id.clone().unwrap_or_else(|| self.group_id.clone())
    }

    fn has_title(&self) -> bool {
        !self.title.trim().is_empty()
    }

    fn has_content(&self) -> bool {
        !self.content.trim().is_empty()
    }
}

/// What the balloons ask their owner to do.
pub enum BalloonEvent {
    /// "Settings…": the notification settings, at the group.
    ShowSettings(SharedString),
    /// "Don't Show Again" (for the project when `project`), for the notification's id.
    DoNotAsk { id: SharedString, project: bool },
}

/// `BalloonLayoutConfiguration.FixedWidth`: 360 and the shadow icons' widths (10 each) beside it.
const FIXED_WIDTH: f32 = 380.;
/// `BalloonLayoutConfiguration.MaxWidth`: wider content wraps at `MaxWidthStyle`.
const MAX_WIDTH: f32 = FIXED_WIDTH - 60.;
/// `MaxWidthStyle`'s "width:240px", in the pixels of Swing's HTML, whose CSS `px` are 1.3 pixels
/// without W3C length units (as `NotificationsUtil.configureHtmlEditorKit` leaves them).
const MAX_WIDTH_STYLE: f32 = 240. * 1.3;
/// `Notification.Shadow.borderInsets`, the shadow around the card.
const SHADOW: f32 = 5.;
/// `ShadowJava2DPainter`'s arc for notifications.
const SHADOW_ARC: f32 = 6.;
/// The content panel's border (`Notification.borderInsets`, the New UI's default 4, 4, 6, 0).
const BORDER_TOP: f32 = 4.;
const BORDER_LEFT: f32 = 4.;
const BORDER_BOTTOM: f32 = 6.;
/// The icon column (`iconPanelWidth`) and the New UI's gap after it (`BorderLayout`'s hgap).
const ICON_PANEL_WIDTH: f32 = 32.;
const ICON_GAP: f32 = 2.;
/// `actionGap`: between actions, and left of the action panel's right end.
const ACTION_GAP: f32 = 16.;
/// `rightActionsOffset` (the New UI's 9, 9), `beforeCloseSpace`, `afterGearSpace` and
/// `beforeGearSpace`.
const RIGHT_ACTIONS_OFFSET: f32 = 9.;
const BEFORE_CLOSE_SPACE: f32 = 5.;
const AFTER_GEAR_SPACE: f32 = 7.;
const BEFORE_GEAR_SPACE: f32 = 15.;
const ICON_SIZE: f32 = 16.;
/// `closeOffset`: the title's room taken by the close button.
const CLOSE_OFFSET: f32 = BEFORE_CLOSE_SPACE + ICON_SIZE + RIGHT_ACTIONS_OFFSET;
/// `allActionsOffset`: the room of both buttons.
const ALL_ACTIONS_OFFSET: f32 = CLOSE_OFFSET + AFTER_GEAR_SPACE + ICON_SIZE;
/// `NotificationBalloonActionProvider.CloseHoverBounds`: a button's area around its icon (its
/// icon's offset, and what it adds to the icon's size).
const HOVER_BOUNDS: (f32, f32, f32, f32) = (5., 5., 12., 10.);
/// How far around an action the mouse is over it too (`createActionPanel`'s `hover`): top, left, bottom, right.
const ACTION_HOVER: (f32, f32, f32, f32) = (8., 5., 8., 7.);
/// The distance of the visible card from the pane's sides (`ActionCenterBalloonLayout`'s 10).
const LAYOUT_GAP: f32 = 10.;
/// `NotificationsManagerImpl`: how long a balloon stays (`BALLOON`, `STICKY_BALLOON`), after the
/// next input.
const DELAY: Duration = Duration::from_millis(10_000);
const STICKY_DELAY: Duration = Duration::from_millis(300_000);
/// `BalloonImpl`'s fade-out: the animation cycle in eight frames.
const FADE_FRAMES: u32 = 8;
const FADE_CYCLE: Duration = Duration::from_millis(200);
/// `ActionCenterBalloonLayout`: balloons shown at once.
const MAX_VISIBLE: usize = 3;
/// The insets of the window's `ActionCenterBalloonLayout` (`ProjectFrameHelper`).
const WINDOW_INSET: f32 = 8.;
/// The border of the line that tells of the folded ones (`CollapseInfo.titleLabel`).
const FOLDED_TOP: f32 = 10.;
const FOLDED_BOTTOM: f32 = 4.;
/// How much of it is under its balloon (`CollapseInfo.calculateSize`).
const FOLDED_OVERLAP: f32 = 7. + 2. * SHADOW;

/// `BalloonLayoutConfiguration`: the spaces of a balloon of two lines or of three.
#[derive(Clone, Copy)]
struct Configuration {
    icon_offset: (f32, f32),
    top: f32,
    title_content: f32,
    content_actions: f32,
    title_actions: f32,
    bottom: f32,
}

impl Configuration {
    fn two_lines() -> Self {
        Self { icon_offset: (10., 11.), top: 11., title_content: 5., content_actions: 5., title_actions: 5., bottom: 14. }
    }

    fn tree_lines() -> Self {
        Self { icon_offset: (10., 7.), top: 7., title_content: 3., content_actions: 7., title_actions: 0., bottom: 8. }
    }
}

/// An action as the action panel shows it.
#[derive(Clone)]
enum ActionItem {
    Button(usize),
    Link(usize),
    /// The "More" drop-down link holding these actions.
    More(Vec<usize>),
    Help,
}

/// Where everything of a balloon goes, in the card's coordinates.
struct Geometry {
    config: Configuration,
    card_height: f32,
    title_y: f32,
    title_height: f32,
    content: Option<ContentGeometry>,
    actions: Vec<(ActionItem, f32, f32, f32, f32)>,
    /// Where the panel with the actions ends. It cuts off what reaches past it.
    actions_end: f32,
    /// The expand or collapse link, when the content is longer than the balloon shows.
    expand: Option<(f32, f32)>,
}

struct ContentGeometry {
    y: f32,
    runs: Vec<Run>,
    lines: Vec<wrapped_text::Line>,
    full_height: f32,
    /// The height shown: the lines' or, collapsed, as many lines as fit.
    height: f32,
    /// Where "..." goes after the last line shown, when collapsed.
    ellipsis: Option<(f32, f32)>,
}

fn label_font(theme: &Theme) -> gpui::Font {
    crate::fonts::ui_font(&theme.ui_font_family)
}

/// Text made safe for a notification's HTML content (`XmlStringUtil.escapeString`).
pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The content's HTML as the balloon's pane shows it: a newline breaks a line too, and links are plain.
fn content_runs(content: &str, font: &gpui::Font, bold: &gpui::Font, color: Hsla) -> Vec<Run> {
    let style = HtmlStyle { font: font.clone(), bold: bold.clone(), color, link: color };
    html::runs(&content.replace('\n', "<br>"), &style).into_iter().map(|run| run.run).collect()
}

/// `calculateContentHeight`: the height of `lines` lines of content.
fn content_height(lines: usize, theme: &Theme, cx: &App) -> f32 {
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    (lines * metrics.height as usize) as f32
}

/// `createBalloon` and `CenteredLayoutWithActions.layoutContainer`: the balloon's layout.
fn layout(notification: &Notification, expanded: bool, window: &Window, cx: &App) -> Geometry {
    let theme = cx.theme();
    let size = theme.ui_font_size;
    let font = label_font(theme);
    let bold = gpui::Font { weight: gpui::FontWeight::SEMIBOLD, ..font.clone() };
    let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
    let measure = |text: &str, font: &gpui::Font| f32::from(java_string_width(text, font, size, window));
    let has_title = notification.has_title();
    let has_content = notification.has_content();
    let has_actions = !notification.actions.is_empty() || notification.help.is_some();
    // `NotificationsUtil.buildHtml`: a title in bold above content.
    let title_font = if has_content { &bold } else { &font };
    let center_width = FIXED_WIDTH - 2. * SHADOW - BORDER_LEFT - ICON_PANEL_WIDTH - ICON_GAP;

    // The content wraps at `MaxWidthStyle` when the notification, as one label, is wider than
    // `MaxWidth`; otherwise at the pane's width.
    let mut content = None;
    let mut full_height = 0.;
    if has_content {
        let color = foreground(theme);
        let runs = content_runs(&notification.content, &font, &bold, color);
        let natural = wrapped_text::layout(&runs, f32::MAX, size, false, window, cx)
            .iter()
            .map(|line| line.pieces.last().map_or(0., |piece| piece.x + measure(&piece.text, &piece.font)))
            .chain(has_title.then(|| measure(&notification.title, title_font)))
            .fold(0., f32::max);
        let wrap = if natural > MAX_WIDTH { MAX_WIDTH_STYLE } else { center_width };
        let lines = wrapped_text::layout(&runs, wrap, size, true, window, cx);
        full_height = wrapped_text::height(&lines);
        content = Some((runs, lines));
    }
    let config = if has_title && has_content && has_actions
        || has_content && content_height(if has_title || has_actions { 1 } else { 2 }, theme, cx) < full_height
    {
        Configuration::tree_lines()
    } else {
        Configuration::two_lines()
    };
    // Collapsed to the lines left by the title and the actions, with an expand link.
    let collapse_lines = 4 - has_title as usize - has_actions as usize;
    let two_line_height = content_height(collapse_lines, theme, cx);
    let collapsible = full_height > two_line_height;
    let collapsed = collapsible && !expanded;
    let max_scroll_height = full_height.min(content_height(10, theme, cx));

    let title_height = if has_title { metrics.height as f32 } else { 0. };
    let content_shown = if !has_content {
        0.
    } else if collapsed {
        two_line_height
    } else {
        max_scroll_height
    };

    // The action panel (`createActionPanel`), a row of the actions with the "More" link
    // collapsing those that don't fit (`KEEP_LEFTMOST`).
    let expand_width = if collapsible && !collapsed { ICON_SIZE } else { 0. };
    let actions_width = center_width - ACTION_GAP - expand_width;
    let button_width = |index: usize| Button::width(&notification.actions[index].text, window, cx);
    let link_size = |text: &str, dropdown: bool| LinkLabel::size(text, dropdown, window, cx);
    let more_text = &more_text(cx);
    let mut items: Vec<ActionItem> = Vec::new();
    if has_actions {
        let count = notification.actions.len();
        // Always the last one.
        let help_width = if notification.help.is_some() { ACTION_GAP + ICON_SIZE } else { 0. };
        if notification.suggestion && count > 0 {
            items.push(ActionItem::Button(0));
            match count {
                1 => {}
                2 => items.push(ActionItem::Link(1)),
                _ => items.push(ActionItem::More((1..count).collect())),
            }
        } else {
            items.extend((0..count).map(ActionItem::Link));
            if count > 1 {
                let width = |items: &[ActionItem]| -> f32 {
                    let widths: Vec<f32> = items
                        .iter()
                        .map(|item| match item {
                            ActionItem::Button(index) => button_width(*index),
                            ActionItem::Link(index) => link_size(&notification.actions[*index].text, false).0,
                            ActionItem::More(_) => link_size(more_text, true).0,
                            ActionItem::Help => ICON_SIZE,
                        })
                        .collect();
                    widths.iter().sum::<f32>() + ACTION_GAP * widths.len().saturating_sub(1) as f32 + help_width
                };
                let mut hidden = Vec::new();
                while width(&items) > actions_width && items.iter().filter(|item| matches!(item, ActionItem::Link(_))).count() > 0 {
                    // The rightmost link goes into "More", which sits last.
                    let last_link = items.iter().rposition(|item| matches!(item, ActionItem::Link(_))).expect("a link");
                    if let ActionItem::Link(index) = items.remove(last_link) {
                        hidden.insert(0, index);
                    }
                    items.retain(|item| !matches!(item, ActionItem::More(_)));
                    items.push(ActionItem::More(hidden.clone()));
                }
            }
        }
        if notification.help.is_some() {
            items.push(ActionItem::Help);
        }
    }
    let mut item_sizes: Vec<(f32, f32)> = items
        .iter()
        .map(|item| match item {
            ActionItem::Button(index) => (button_width(*index), crate::button::height(cx)),
            ActionItem::Link(index) => link_size(&notification.actions[*index].text, false),
            ActionItem::More(_) => link_size(more_text, true),
            ActionItem::Help => (ICON_SIZE, ICON_SIZE),
        })
        .collect();
    // `checkActionWidth`: a button and what is beside it are cut to fit, neither to less than a half. Two halves leave no room for
    // the gap between them, so that the second reaches past the end of the panel.
    if let (true, [first, second]) = (notification.suggestion, &mut item_sizes[..]) {
        let (over, half) = (first.0 + ACTION_GAP + second.0 - actions_width, (actions_width / 2.).floor());
        if over > 0. && first.0 > half && second.0 > half {
            (first.0, second.0) = (half, half);
        } else if over > 0. {
            let longer = if first.0 > half { first } else { second };
            longer.0 -= over;
        }
    }
    let actions_height = item_sizes.iter().map(|&(_, height)| height).fold(0., f32::max);
    let expand_height = if collapsible && !collapsed { ICON_SIZE } else { 0. };

    // `CenteredLayoutWithActions.layoutSize`.
    let mut center_height = config.top + title_height + content_shown + actions_height.max(expand_height) + config.bottom;
    if title_height > 0. && content_shown > 0. {
        center_height += config.title_content;
    }
    if content_shown > 0. && actions_height > 0. {
        center_height += config.content_actions;
    }
    if title_height > 0. && actions_height > 0. {
        center_height += config.title_actions;
    }
    let icon_height = 2. * config.icon_offset.1 + ICON_SIZE;
    let card_height = center_height.max(icon_height) + BORDER_TOP + BORDER_BOTTOM;

    // `layoutContainer`, in the center panel, then moved into the card.
    let center_x = BORDER_LEFT + ICON_PANEL_WIDTH + ICON_GAP;
    let mut top = config.top;
    let title_y = top;
    if has_title {
        top += title_height;
        if has_content {
            top += config.title_content;
        } else if !items.is_empty() {
            top += config.title_actions;
        }
    }
    let content = content.map(|(runs, lines)| {
        // "..." over the last character of the last line shown (`getCollapsedTextEndLocation`): the space it wrapped at, or its
        // line break.
        let ellipsis = collapsed
            .then(|| {
                let line = lines.iter().take_while(|line| line.top + line.height <= two_line_height).last()?;
                let end = line.pieces.last().map_or(0., |piece| {
                    let last = if line.breaks { None } else { piece.text.char_indices().next_back() };
                    piece.x + measure(last.map_or(&piece.text, |(start, _)| &piece.text[..start]), &piece.font)
                });
                Some((center_x + end.floor(), BORDER_TOP + top + line.top))
            })
            .flatten();
        ContentGeometry { y: BORDER_TOP + top, runs, lines, full_height, height: content_shown, ellipsis }
    });
    let expand = collapsible.then(|| {
        let x = center_x + center_width - ICON_SIZE - RIGHT_ACTIONS_OFFSET;
        let y = if collapsed {
            // Beside the last line shown.
            content.as_ref().and_then(|content| content.ellipsis.map(|(_, y)| y)).unwrap_or(BORDER_TOP + top)
        } else {
            BORDER_TOP + center_height - ICON_SIZE - config.bottom
        };
        (x, y)
    });
    let panel_y = BORDER_TOP + center_height - actions_height - config.bottom;
    let mut x = center_x;
    let actions = items
        .into_iter()
        .zip(item_sizes)
        .map(|(item, (width, height))| {
            // `HorizontalLayout(CENTER)`: each centered in the row's height.
            let placed = (item, x, panel_y + ((actions_height - height) / 2.).floor(), width, height);
            x += width + ACTION_GAP;
            placed
        })
        .collect();
    let actions_end = center_x + actions_width;
    Geometry { config, card_height, title_y: BORDER_TOP + title_y, title_height, content, actions, actions_end, expand }
}

fn foreground(theme: &Theme) -> Hsla {
    theme.color_or("Notification.foreground", 0xD1D3D9)
}

fn fill(theme: &Theme) -> Hsla {
    theme.color_or("Notification.background", 0x33353B)
}

/// A balloon's timer (`BalloonImpl.startSmartFadeoutTimer`).
#[derive(Clone, Copy)]
enum Timer {
    /// Waiting for the next input to count this much down.
    Waiting(Duration),
    Running(Instant),
    /// Paused with this much left, the mouse over the balloon.
    Paused(Duration),
    Fading,
}

/// The notifications folded into the line under a balloon (`CollapseInfo`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Folded {
    count: usize,
    /// It calls them suggestions, as the one was that made the first of them give way (`titleEnd`).
    suggestions: bool,
}

/// The `GradientViewport`'s insets at the top and the bottom.
const GRADIENT: f32 = 10.;

struct Balloon {
    id: u64,
    notification: Notification,
    folded: Option<Folded>,
    expanded: bool,
    /// Its text's, which scrolls when it is long.
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
    /// The mouse was over it when it last moved (`BalloonImpl.myLastMoveWasInsideBalloon`).
    hovered: bool,
    /// The button at the top right that the mouse is over.
    button: Option<ActionButton>,
    timer: Timer,
    /// Each change of the timer outdates the tasks of the one before.
    generation: u64,
    opacity: f32,
    /// The balloon's bounds in the window, for the "more" popup.
    bounds: Rc<std::cell::Cell<Bounds<Pixels>>>,
}

/// A button at the top right (`BalloonImpl.ActionButton`, of `NotificationBalloonActionProvider`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ActionButton {
    Close,
    More,
}

/// The balloons of a window (`ActionCenterBalloonLayout`): the oldest at the bottom, each newer
/// one right above it.
pub struct NotificationBalloons {
    balloons: Vec<Balloon>,
    next_id: u64,
    menu: ContextMenu,
    /// The balloon that menu is of.
    menu_of: u64,
}

impl EventEmitter<BalloonEvent> for NotificationBalloons {}

impl NotificationBalloons {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The timers stop while the window is inactive, until the next input after it is
        // active again (`BalloonImpl`'s activation listener).
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                for balloon in &mut this.balloons {
                    if let Timer::Running(deadline) = balloon.timer {
                        balloon.timer = Timer::Waiting(deadline.saturating_duration_since(Instant::now()));
                        balloon.generation += 1;
                    }
                }
                cx.notify();
            }
        })
        .detach();
        Self { balloons: Vec::new(), next_id: 0, menu: ContextMenu::default(), menu_of: 0 }
    }

    /// Shows a balloon for the notification (`NotificationsManagerImpl.showNotification`).
    pub fn notify(&mut self, notification: Notification, cx: &mut Context<Self>) {
        self.next_id += 1;
        let delay = if notification.sticky { STICKY_DELAY } else { DELAY };
        let scroll = ScrollHandle::new();
        let mut balloon = Balloon {
            id: self.next_id,
            notification,
            folded: None,
            expanded: false,
            scrollbar: crate::scrollbar::for_handle(&scroll, cx),
            scroll,
            hovered: false,
            button: None,
            timer: Timer::Waiting(delay),
            generation: 0,
            opacity: 1.,
            bounds: Rc::default(),
        };
        if self.balloons.len() >= MAX_VISIBLE {
            self.fold_for(&mut balloon, cx);
        }
        self.balloons.push(balloon);
        cx.notify();
    }

    /// Hides the notification's balloon (`Notification.expire`).
    pub fn expire(&mut self, notification: &NotificationHandle, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.balloons.iter().filter(|it| it.notification.handle == *notification).map(|balloon| balloon.id).collect();
        ids.into_iter().for_each(|id| self.remove(id, cx));
    }

    /// Hides the notifications with this id (`VcsNotifier.hideAllNotificationsById`) that `gone` tells of.
    pub fn expire_id(&mut self, display_id: &str, gone: impl Fn(&Notification) -> bool, cx: &mut Context<Self>) {
        let has_id = |notification: &Notification| notification.display_id.as_ref().is_some_and(|id| id.as_ref() == display_id);
        let is_gone = |notification: &Notification| has_id(notification) && gone(notification);
        let ids: Vec<_> = self.balloons.iter().filter(|it| is_gone(&it.notification)).map(|balloon| balloon.id).collect();
        ids.into_iter().for_each(|id| self.remove(id, cx));
    }

    /// Shows the whole text of each balloon, as the arrow does, or shortens it again.
    pub fn expand_all(&mut self, expanded: bool, cx: &mut Context<Self>) {
        for balloon in &mut self.balloons {
            balloon.expanded = expanded;
        }
        cx.notify();
    }

    /// Makes room for a new balloon: the oldest gives way of its own kind, or without two of these, of the other. The next of the same
    /// kind, which may be the new one, tells of it (`doCollapse`).
    fn fold_for(&mut self, new: &mut Balloon, cx: &mut Context<Self>) {
        let kind = new.notification.suggestion;
        let of_kind = |kind: bool| self.balloons.iter().enumerate().filter(move |(_, balloon)| balloon.notification.suggestion == kind);
        let mut same = of_kind(kind).map(|(index, _)| index);
        let (old, host) = match (same.next(), same.next()) {
            (Some(old), host) => (old, host),
            (None, _) => (0, Some(1)),
        };
        let mut folded = self.balloons[old].folded.take().unwrap_or(Folded { count: 0, suggestions: kind });
        folded.count += 1;
        let old = self.balloons[old].id;
        host.map_or(new, |host| &mut self.balloons[host]).folded = Some(folded);
        self.remove(old, cx);
    }

    /// Lets the oldest go that a small window has no room for (`BalloonLayoutImpl.relayout`).
    fn fit(&mut self, window: &Window, cx: &mut Context<Self>) {
        let room = f32::from(window.viewport_size().height) - 2. * WINDOW_INSET;
        let height = |balloon: &Balloon, cx: &App| {
            let below = balloon.folded.map_or(0., |_| folded_height(cx) - FOLDED_OVERLAP);
            layout(&balloon.notification, balloon.expanded, window, cx).card_height + 2. * SHADOW + below
        };
        let mut heights: Vec<(u64, f32)> = self.balloons.iter().map(|balloon| (balloon.id, height(balloon, cx))).collect();
        while heights.iter().map(|(_, height)| height).sum::<f32>() > room {
            self.remove(heights.remove(0).0, cx);
        }
    }

    /// An input event in the window: waiting timers start (`BalloonImpl`'s AWT event listener).
    pub fn input_event(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !window.is_window_active() {
            return;
        }
        let waiting: Vec<u64> = self.balloons.iter().filter(|b| matches!(b.timer, Timer::Waiting(_)) && !b.hovered).map(|b| b.id).collect();
        for id in waiting {
            if let Some(Timer::Waiting(left)) = self.balloon(id).map(|b| b.timer) {
                self.run_timer(id, left, cx);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.balloons.is_empty()
    }

    /// Where the newest one starts in the window as last laid out (`topBalloonComponent`).
    pub fn top(&self) -> Option<Pixels> {
        self.balloons.last().map(|balloon| balloon.bounds.get()).filter(|bounds| !bounds.is_empty()).map(|bounds| bounds.top())
    }

    fn balloon(&mut self, id: u64) -> Option<&mut Balloon> {
        self.balloons.iter_mut().find(|balloon| balloon.id == id)
    }

    fn run_timer(&mut self, id: u64, left: Duration, cx: &mut Context<Self>) {
        let Some(balloon) = self.balloon(id) else { return };
        balloon.timer = Timer::Running(Instant::now() + left);
        balloon.generation += 1;
        let generation = balloon.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(left).await;
            this.update(cx, |this, cx| {
                if this.balloon(id).is_some_and(|balloon| balloon.generation == generation) {
                    this.fade_out(id, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// `BalloonImpl.hide` with the animation on: the balloon fades out over the cycle, then goes.
    fn fade_out(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(balloon) = self.balloon(id) else { return };
        balloon.timer = Timer::Fading;
        balloon.generation += 1;
        let generation = balloon.generation;
        cx.spawn(async move |this, cx| {
            for frame in (0..FADE_FRAMES).rev() {
                cx.background_executor().timer(FADE_CYCLE / FADE_FRAMES).await;
                let going = this
                    .update(cx, |this, cx| {
                        let Some(balloon) = this.balloon(id).filter(|balloon| balloon.generation == generation) else { return false };
                        balloon.opacity = frame as f32 / FADE_FRAMES as f32;
                        if frame == 0 {
                            this.remove(id, cx);
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !going {
                    return;
                }
            }
        })
        .detach();
    }

    /// Hides the balloon at once (its close button, or an expiring action).
    fn remove(&mut self, id: u64, cx: &mut Context<Self>) {
        self.balloons.retain(|balloon| balloon.id != id);
        // Its menu goes with it (`Disposer.register(myBalloon, popup)`, `BalloonPopupSupport`).
        if self.menu_of == id {
            self.menu.close(cx);
        }
        cx.notify();
    }

    /// `BalloonLayoutImpl.closeAll`.
    pub fn remove_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.balloons.iter().map(|balloon| balloon.id).collect();
        ids.into_iter().for_each(|id| self.remove(id, cx));
    }

    /// The mouse entered or left a balloon: its timer pauses, keeping what is left, or runs on
    /// (`BalloonImpl`'s mouse listener).
    fn hover(&mut self, id: u64, hovered: bool, cx: &mut Context<Self>) {
        let Some(balloon) = self.balloon(id) else { return };
        balloon.hovered = hovered;
        match (hovered, balloon.timer) {
            (true, Timer::Running(deadline)) => {
                balloon.timer = Timer::Paused(deadline.saturating_duration_since(Instant::now()));
                balloon.generation += 1;
            }
            (false, Timer::Paused(left)) => self.run_timer(id, left, cx),
            _ => {}
        }
        cx.notify();
    }

    /// The mouse moved to `position` in the window, over the window itself or over a menu in front of it: it is over a balloon by its
    /// place alone (`BalloonImpl.isInside`), but over a button only in the balloon's own window.
    fn mouse_moved(&mut self, position: Option<gpui::Point<Pixels>>, own_window: bool, cx: &mut Context<Self>) {
        let mut entered = Vec::new();
        for balloon in &mut self.balloons {
            let bounds = balloon.bounds.get();
            let at =
                position.map(|position| (f32::from(position.x - bounds.left()) - SHADOW, f32::from(position.y - bounds.top()) - SHADOW));
            let size = (f32::from(bounds.size.width) - 2. * SHADOW, f32::from(bounds.size.height) - 2. * SHADOW);
            let hovered = at.is_some_and(|at| crate::ide_tooltip::contains((0., 0., size.0, size.1), at));
            let buttons = [(ActionButton::Close, close_button_bounds()), (ActionButton::More, more_button_bounds())];
            let over = |bounds| own_window && hovered && at.is_some_and(|at| crate::ide_tooltip::contains(bounds, at));
            let button = buttons.into_iter().find(|(_, bounds)| over(*bounds)).map(|(button, _)| button);
            if balloon.button != button {
                balloon.button = button;
                cx.notify();
            }
            if balloon.hovered != hovered {
                entered.push((balloon.id, hovered));
            }
        }
        for (id, hovered) in entered {
            self.hover(id, hovered, cx);
        }
    }

    /// The mouse left the window. What is under it in the menu tells whether it is still over the balloon.
    fn mouse_left(&mut self, cx: &mut Context<Self>) {
        if !self.menu.is_open() {
            return self.mouse_moved(None, true, cx);
        }
        for balloon in self.balloons.iter_mut().filter(|balloon| balloon.button.is_some()) {
            balloon.button = None;
            cx.notify();
        }
    }

    /// Follows the mouse in the window (`BalloonImpl.myAwtActivityListener`).
    fn mouse_listener(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (moved, left) = (cx.weak_entity(), cx.weak_entity());
        let listen = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                // Not of a drag (`MOUSE_DRAGGED`).
                if phase == DispatchPhase::Capture && event.pressed_button.is_none() {
                    moved.update(cx, |this, cx| this.mouse_moved(Some(event.position), true, cx)).ok();
                }
            });
            window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    left.update(cx, |this, cx| this.mouse_left(cx)).ok();
                }
            });
        };
        canvas(|_, _, _| (), listen).absolute().size_0()
    }

    /// Shows a menu of the balloon's, which goes with it.
    fn show_menu(
        &mut self,
        id: u64,
        entries: Vec<ListEntry>,
        position: gpui::Point<Pixels>,
        on_choose: impl Fn(&mut Self, SharedString, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu_of = id;
        let mouse_moved = Self::mouse_moved_in_menu(window, cx);
        let popup = cx.new(|cx| {
            ListPopup::new(None, entries, cx).with_style(crate::list_popup::ListStyle::actions()).with_on_mouse_move(mouse_moved)
        });
        ContextMenu::show_popup(self, |this| &mut this.menu, popup, position, None, on_choose, window, cx);
    }

    /// What a menu of a balloon's tells where on the screen the mouse is over it.
    fn mouse_moved_in_menu(window: &Window, cx: &Context<Self>) -> impl Fn(gpui::Point<Pixels>, &mut App) + 'static {
        let (this, own) = (cx.weak_entity(), window.window_handle());
        move |on_screen, cx| {
            own.update(cx, |_, window, cx| {
                let position = on_screen - window.bounds().origin;
                this.update(cx, |this, cx| this.mouse_moved(Some(position), false, cx)).ok();
            })
            .ok();
        }
    }

    /// `NotificationBalloonActionProvider.showMorePopup`, under the "more" button.
    fn show_more(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(balloon) = self.balloons.iter().find(|balloon| balloon.id == id) else { return };
        let bounds = balloon.bounds.get();
        let (x, y, _, height) = more_button_bounds();
        let position = point(bounds.origin.x + px(SHADOW + x), bounds.origin.y + px(SHADOW + y + height));
        let entries = vec![
            ListEntry::Item(ListItem::new("settings", "Settings\u{2026}")),
            ListEntry::Separator,
            ListEntry::Item(ListItem::new("project", "Don\u{2019}t Show Again For This Project")),
            ListEntry::Item(ListItem::new("app", "Don\u{2019}t Show Again")),
        ];
        self.show_menu(
            id,
            entries,
            position,
            move |this, chosen, _, cx| {
                let Some(balloon) = this.balloons.iter().find(|balloon| balloon.id == id) else { return };
                let notification = &balloon.notification;
                match chosen.as_ref() {
                    "settings" => cx.emit(BalloonEvent::ShowSettings(notification.group_id.clone())),
                    // `handleDoNotAsk`: the id is suppressed and the notification expires.
                    "project" | "app" => {
                        cx.emit(BalloonEvent::DoNotAsk { id: notification.do_not_ask_id(), project: chosen.as_ref() == "project" });
                        this.remove(id, cx);
                    }
                    _ => {}
                }
            },
            window,
            cx,
        );
    }

    fn render_balloon(&self, balloon: &Balloon, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let notification = &balloon.notification;
        let geometry = layout(notification, balloon.expanded, window, cx);
        let width = FIXED_WIDTH;
        let height = geometry.card_height + 2. * SHADOW;
        let card_width = width - 2. * SHADOW;
        let fill = fill(theme);
        let text_color = foreground(theme);
        let size = theme.ui_font_size;
        let font = label_font(theme);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        let id = balloon.id;
        let center_x = BORDER_LEFT + ICON_PANEL_WIDTH + ICON_GAP;
        let center_width = card_width - BORDER_LEFT - ICON_PANEL_WIDTH - ICON_GAP;
        let arc = theme.int("Notification.arc", 12) as f32 / 2.;

        let mut card = div()
            .id(("balloon", id))
            // What is behind it hears nothing of the mouse, nor sets the cursor; its shadow lets the mouse through
            // (`BalloonImpl.MyComponent.contains`).
            .occlude()
            // `BalloonImpl.myHideOnCloseClick`: before anything in it hears of the press.
            .capture_any_mouse_down(cx.listener(move |this, event, window, cx| {
                if is_close_press(event) {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.remove(id, cx);
                }
            }))
            .absolute()
            .left(px(SHADOW))
            .top(px(SHADOW))
            .w(px(card_width))
            .h(px(geometry.card_height))
            .rounded(px(arc))
            .bg(fill)
            // The ring (`paintBorder`'s stroke half a pixel in), under the children.
            .child(
                div().absolute().size_full().rounded(px(arc)).border_1().border_color(theme.color_or("Notification.borderColor", 0x33353B)),
            );
        // The type's icon (`iconComponent`).
        card = card.child(
            div()
                .absolute()
                .left(px(BORDER_LEFT + geometry.config.icon_offset.0))
                .top(px(BORDER_TOP + geometry.config.icon_offset.1))
                .child(crate::icon(notification.kind.icon())),
        );
        if geometry.title_height > 0. {
            let title_font =
                if notification.has_content() { gpui::Font { weight: gpui::FontWeight::SEMIBOLD, ..font.clone() } } else { font.clone() };
            let baseline = metrics.label_baseline(0, geometry.title_height as i32);
            card = card.child(
                div()
                    .absolute()
                    .left(px(center_x))
                    .top(px(geometry.title_y))
                    .w(px(center_width - CLOSE_OFFSET))
                    .h(px(geometry.title_height))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(metrics.top_for_baseline(baseline))
                            .line_height(metrics.line_height())
                            .whitespace_nowrap()
                            .font(title_font)
                            .text_size(size)
                            .text_color(text_color)
                            .child(notification.title.clone()),
                    ),
            );
        }
        if let Some(content) = &geometry.content {
            let text = WrappedText::new(content.runs.clone(), center_width, size).laid_out(content.lines.clone());
            // `TextCaret`: not while there is more of it than shows. Opened again nothing is selected (`text.select(0, 0)`).
            let text = match geometry.expand.is_some() && !balloon.expanded {
                true => text,
                false => text.selectable(Selectable {
                    scroll: Some(balloon.scroll.clone()),
                    ..Selectable::new(("balloon-selection", id), SelectableKind::EditorPane)
                }),
            };
            let scrolls = balloon.expanded && content.height < content.full_height;
            // `CenteredLayoutWithActions`: a pane that scrolls ends a pixel before the border.
            let width = if scrolls { center_width - 1. } else { center_width };
            let place = div().absolute().left(px(center_x)).top(px(content.y)).w(px(width)).h(px(content.height));
            card = card.child(if scrolls {
                // `VERTICAL_SCROLLBAR_AS_NEEDED`, in a `GradientViewport`.
                let text = div().id(("balloon-text", id)).size_full().overflow_y_scroll().track_scroll(&balloon.scroll).child(text);
                let insets = gpui::Edges { top: GRADIENT, bottom: GRADIENT, ..Default::default() };
                let edges = GradientEdges::new(insets, fill).for_scroll_bars();
                let pane = div().relative().size_full().child(text).child(edges.over(&balloon.scroll));
                place.child(vertical_pane(pane, &balloon.scroll, &balloon.scrollbar, cx).size_full())
            } else {
                place.overflow_hidden().child(text)
            });
            if let Some((x, y)) = content.ellipsis {
                card = card.child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y) + metrics.top_for_baseline(metrics.ascent))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .font(font.clone())
                        .text_size(size)
                        .text_color(text_color)
                        .child("..."),
                );
            }
        }
        if let Some((x, y)) = geometry.expand {
            let icon = if balloon.expanded { "expui/general/chevronUp.svg" } else { "expui/general/chevronDown.svg" };
            // `HoverAdapter`: the text shortened, or once it is all there the arrow's row, does what the arrow does.
            let (area_y, area_height) = match &geometry.content {
                Some(content) if !balloon.expanded => (content.y, content.height),
                _ => (y - 5., ICON_SIZE + 12.),
            };
            card = card.child(div().absolute().left(px(x)).top(px(y)).child(crate::icon(icon))).child(
                div().id(("balloon-expand", id)).absolute().left_0().top(px(area_y)).w_full().h(px(area_height)).cursor_pointer().on_click(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(balloon) = this.balloon(id) {
                            balloon.expanded = !balloon.expanded;
                            balloon.scroll.set_offset(Point::default());
                        }
                        cx.notify();
                    }),
                ),
            );
        }
        let link_color = theme.color_or("Notification.linkForeground", 0x71A1FE);
        for (item, x, y, width, height) in &geometry.actions {
            // The text in its tooltip, if its width was cut (`cutWidth`).
            let mut whole = None;
            let element: AnyElement = match item {
                ActionItem::Button(index) => {
                    let action = notification.actions[*index].clone();
                    let unported = action.unported;
                    let (above, left, below, right) = ACTION_HOVER;
                    let button_bounds = gpui::Bounds::new(gpui::point(px(SHADOW + x), px(SHADOW + y)), gpui::size(px(*width), px(*height)));
                    let balloon_bounds = balloon.bounds.clone();
                    let run = self.action_handler(id, action.clone(), cx);
                    card = card.child(
                        div()
                            .id(("balloon-button-hover", id))
                            .absolute()
                            .left(px(x - left))
                            .top(px(y - above))
                            .w(px(left + width + right))
                            .h(px(above + height + below))
                            .on_click(move |event, window, cx| {
                                // The button hears of its own clicks itself.
                                if !(button_bounds + balloon_bounds.get().origin).contains(&event.position()) {
                                    run(event, window, cx);
                                }
                            }),
                    );
                    whole = Some(action.text.clone()).filter(|text| *width < Button::width(text, window, cx));
                    let button = Button::new(("balloon-button", id), action.text.clone())
                        .fixed_width(*width)
                        .colors(
                            cx.theme().color_or("Notification.Button.background", 0x33353B),
                            cx.theme().color_opt("Notification.Button.borderColor").unwrap_or_else(|| rgba(0xFFFFFF3B).into()),
                            cx.theme().color_or("Notification.Button.foreground", 0xD1D3D9),
                        )
                        .on_click(self.action_handler(id, action, cx));
                    crate::unported::wrap(button, unported)
                }
                ActionItem::Link(index) => {
                    let action = notification.actions[*index].clone();
                    let unported = action.unported;
                    whole = Some(action.text.clone()).filter(|text| *width < LinkLabel::size(text, false, window, cx).0);
                    let text = clip_string(&action.text, *width, &font, size, window);
                    let link = LinkLabel::new(("balloon-link", id * 100 + *index as u64), text)
                        .color(link_color)
                        .reach(ACTION_HOVER)
                        .on_click(self.action_handler(id, action, cx));
                    crate::unported::wrap(link, unported)
                }
                ActionItem::More(hidden) => {
                    let actions: Vec<NotificationAction> = hidden.iter().map(|&index| notification.actions[index].clone()).collect();
                    let (card, (x, y, width, height)) = (balloon.bounds.clone(), (*x, *y, *width, *height));
                    LinkLabel::new(("balloon-more-link", id), more_text(cx))
                        .color(link_color)
                        .reach(ACTION_HOVER)
                        .more_icon()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let place = card.get().origin + point(px(SHADOW + x), px(SHADOW + y));
                            this.show_more_actions(id, actions.clone(), Bounds::new(place, gpui::size(px(width), px(height))), window, cx)
                        }))
                        .into_any_element()
                }
                ActionItem::Help => {
                    let Some((title, text)) = notification.help.clone() else { continue };
                    crate::form::titled_context_help(("balloon-help", id), title, text, window, cx)
                }
            };
            let mut place = div().id(("balloon-action", id * 100 + *x as u64)).absolute().left(px(*x)).top(px(*y)).child(element);
            if x + width > geometry.actions_end {
                let reach = ACTION_HOVER.1;
                place = place.left(px(x - reach)).pl(px(reach)).w(px(geometry.actions_end - x + reach)).overflow_x_hidden();
            }
            card = card.child(match whole {
                Some(text) => HelpTooltip::new(text).install_on(place, ("balloon-action-tooltip", id * 100 + *x as u64), window, cx),
                None => place,
            });
        }
        if balloon.hovered {
            card = card.children(self.render_buttons(&geometry, center_x, card_width, fill, id, balloon.button, window, cx));
        }

        let bounds = balloon.bounds.clone();
        let hidden = balloon.folded.map(|_| HiddenSide::Bottom);
        let balloon_itself = div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .opacity(balloon.opacity)
            .children(Shadow::Notification.paint_without(hidden, width, height, SHADOW_ARC, None, cx.theme()))
            .child(card)
            .child(canvas(move |element_bounds, _, _| bounds.set(element_bounds), |_, _, _, _| {}).absolute().size_full());
        let Some(folded) = balloon.folded else { return balloon_itself.into_any_element() };
        // Its line reaches under it.
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height + folded_height(cx) - FOLDED_OVERLAP))
            .child(self.render_folded(id, folded, window, cx).top(px(height - FOLDED_OVERLAP)))
            .child(balloon_itself)
            .into_any_element()
    }

    /// The line that tells of the notifications folded into it (`CollapseInfo`).
    fn render_folded(&self, id: u64, folded: Folded, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let (width, height) = (FIXED_WIDTH, folded_height(cx));
        let metrics = folded_metrics(cx);
        let arc = theme.int("Notification.arc", 12) as f32 / 2.;
        let (text, font, size) = (folded_text(folded, cx), label_font(theme), theme.ui_font_size - px(1.));
        let x = centered(width - 2. * SHADOW, java_string_width(&text, &font, size, window).into());
        let text = div()
            .absolute()
            .left(px(x))
            .top(metrics.top_for_baseline(FOLDED_TOP as i32 + metrics.ascent))
            .line_height(metrics.line_height())
            .whitespace_nowrap()
            .font(font)
            .text_size(size)
            .text_color(theme.color_or("Notification.MoreButton.foreground", 0x8C8C8C))
            .child(text);
        let card = div()
            .id(("balloon-folded", id))
            .occlude()
            // `BalloonImpl.myHideOnCloseClick`.
            .capture_any_mouse_down(cx.listener(move |this, event, _, cx| {
                if !is_close_press(event) {
                    return;
                }
                cx.stop_propagation();
                if let Some(balloon) = this.balloon(id) {
                    balloon.folded = None;
                }
                cx.notify();
            }))
            .absolute()
            .left(px(SHADOW))
            .top(px(SHADOW))
            .w(px(width - 2. * SHADOW))
            .h(px(height - 2. * SHADOW))
            .rounded(px(arc))
            .bg(theme.color_or("Notification.MoreButton.background", 0x3A3C3D))
            .child(
                div().absolute().size_full().rounded(px(arc)).border_1().border_color(theme.color_or("Notification.borderColor", 0x33353B)),
            )
            .cursor_pointer()
            .child(text)
            // It opens the Notifications tool window, which shows nothing yet (`ActionCenter.showLog`).
            .unported();
        div()
            .absolute()
            .left_0()
            .w(px(width))
            .h(px(height))
            .children(Shadow::Notification.paint_without(Some(HiddenSide::TopCorners), width, height, SHADOW_ARC, None, theme))
            .child(card)
    }

    /// The close and "more" buttons at the top right, over a mask that hides the title under them
    /// (`NotificationCenterPanel.paintChildren`).
    fn render_buttons(
        &self,
        geometry: &Geometry,
        center_x: f32,
        card_width: f32,
        fill: Hsla,
        id: u64,
        over: Option<ActionButton>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let mut elements = Vec::new();
        let center_width = card_width - center_x;
        let mask_height = if geometry.title_height > 0. {
            geometry.title_height
        } else {
            geometry.content.as_ref().and_then(|content| content.lines.first().map(|line| line.height)).unwrap_or(0.)
        };
        let mask_x = center_x + center_width - ALL_ACTIONS_OFFSET - 5.;
        let mask_y = BORDER_TOP + geometry.config.top;
        elements.push(
            div().absolute().left(px(mask_x)).top(px(mask_y)).w(px(ALL_ACTIONS_OFFSET)).h(px(mask_height)).bg(fill).into_any_element(),
        );
        let faded = Hsla { a: fill.a * 0.2, ..fill };
        elements.push(
            gradient_rect(
                (mask_x - BEFORE_GEAR_SPACE, mask_y, BEFORE_GEAR_SPACE, mask_height),
                (0., 0.),
                faded,
                (BEFORE_GEAR_SPACE, 0.),
                fill,
            )
            .into_any_element(),
        );
        let hover = theme.color_opt("Notification.iconHoverBackground").unwrap_or_else(|| rgba(0xFFFFFF17).into());
        let button_radius = crate::current_theme::button_radius(theme);
        let button = |button: ActionButton, name: &'static str, icon: &'static str, (x, y, w, h): (f32, f32, f32, f32)| {
            div()
                .id((name, id))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                // The hover: a rounded square two pixels around the icon.
                .when(over == Some(button), |element| {
                    element.child(
                        div()
                            .absolute()
                            .left(px(HOVER_BOUNDS.0 - 2.))
                            .top(px(HOVER_BOUNDS.1 - 2.))
                            .size(px(ICON_SIZE + 4.))
                            .rounded(button_radius)
                            .bg(hover),
                    )
                })
                .child(div().absolute().left(px(HOVER_BOUNDS.0)).top(px(HOVER_BOUNDS.1)).child(crate::icon(icon)))
        };
        let with_tooltip =
            |text: SharedString, name: &'static str, button: gpui::Stateful<gpui::Div>, window: &mut Window, cx: &mut App| {
                HelpTooltip::new(text).install_on(button, (name, id), window, cx)
            };
        elements.push(
            with_tooltip(
                close_tooltip(),
                "balloon-close-tooltip",
                button(ActionButton::Close, "balloon-close", "expui/general/close.svg", close_button_bounds()),
                window,
                cx,
            )
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| match event.modifiers().alt {
                true => this.remove_all(cx),
                false => this.remove(id, cx),
            }))
            .into_any_element(),
        );
        elements.push(
            with_tooltip(
                MORE_TOOLTIP.into(),
                "balloon-gear-tooltip",
                button(ActionButton::More, "balloon-gear", "expui/general/moreVertical.svg", more_button_bounds()),
                window,
                cx,
            )
            .on_click(cx.listener(move |this, _, window, cx| this.show_more(id, window, cx)))
            .into_any_element(),
        );
        elements
    }

    /// Runs an action, then expires the notification when the action does.
    fn action_handler(
        &self,
        id: u64,
        action: NotificationAction,
        cx: &Context<Self>,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let this = cx.weak_entity();
        move |_, window, cx| {
            (action.run)(window, cx);
            if action.expire {
                this.update(cx, |this, cx| this.remove(id, cx)).ok();
            }
        }
    }

    /// The popup menu of the "More" link at `link`, with the actions that it holds (`NotificationsManagerImpl.showPopup`).
    fn show_more_actions(
        &mut self,
        id: u64,
        actions: Vec<NotificationAction>,
        link: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = actions
            .iter()
            .enumerate()
            .map(|(index, action)| MenuEntry::Item(MenuItem::new(index.to_string(), action.text.clone())))
            .collect();
        let choose = move |this: &mut Self, chosen: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            let Some(action) = chosen.parse::<usize>().ok().and_then(|index| actions.get(index)) else { return };
            (action.run)(window, cx);
            if action.expire {
                this.remove(id, cx);
            }
        };
        self.menu_of = id;
        ContextMenu::show(self, |this| &mut this.menu, entries, crate::inline_banner::more_menu_place(link), choose, window, cx);
        self.menu.follow_mouse(Self::mouse_moved_in_menu(window, cx), cx);
    }
}

/// `tooltip.turn.notification.off`.
const MORE_TOOLTIP: &str = "Turn off or change behavior";

/// `tooltip.close.notification`.
fn close_tooltip() -> SharedString {
    let alt = if cfg!(target_os = "macos") { "\u{2325}" } else { "Alt+" };
    format!("Close. {alt}click to close all notifications").into()
}

/// The metrics of that line's font (`JBFont.medium`).
fn folded_metrics(cx: &App) -> FontMetrics {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, theme.ui_font_size - px(1.), gpui::FontWeight::NORMAL, cx)
}

/// The height of that line with its shadow (`CollapseInfo.fullHeight`).
fn folded_height(cx: &App) -> f32 {
    FOLDED_TOP + folded_metrics(cx).height as f32 + FOLDED_BOTTOM + 2. * SHADOW
}

/// `notifications.collapse.balloon.title`.
fn folded_text(folded: Folded, cx: &App) -> SharedString {
    const BUNDLE: &str = "messages.IdeBundle";
    let count = folded.count.to_string();
    let (key, one) = if folded.suggestions { ("suggestion", "suggestion") } else { ("timeline", "notification") };
    let what = ActionTexts::message(BUNDLE, &format!("notifications.collapse.balloon.title.{key}"), &[&count], cx)
        .unwrap_or_else(|| if folded.count == 1 { one.into() } else { format!("{one}s").into() });
    ActionTexts::message(BUNDLE, "notifications.collapse.balloon.title", &[&count, &what], cx)
        .unwrap_or_else(|| format!("{count} more {what}").into())
}

/// The text of the link to the actions that don't fit.
pub(crate) fn more_text(cx: &App) -> SharedString {
    ActionTexts::message("messages.IdeCoreBundle", "notifications.action.more", &[], cx).unwrap_or_else(|| "More".into())
}

/// The close button's area in the card (`NotificationBalloonActionProvider.layout`): its icon
/// `rightActionsOffset` in from the top right, within `CloseHoverBounds` around it.
fn close_button_bounds() -> (f32, f32, f32, f32) {
    let card_width = FIXED_WIDTH - 2. * SHADOW;
    let icon_x = card_width - ICON_SIZE - RIGHT_ACTIONS_OFFSET;
    let (left, top, width, height) = HOVER_BOUNDS;
    (icon_x - left, RIGHT_ACTIONS_OFFSET - top, ICON_SIZE + width, ICON_SIZE + height)
}

/// The "more" button's area: its icon `gearCloseSpace` left of the close icon.
fn more_button_bounds() -> (f32, f32, f32, f32) {
    let (x, y, width, height) = close_button_bounds();
    (x - ICON_SIZE - AFTER_GEAR_SPACE - BEFORE_CLOSE_SPACE, y, width, height)
}

impl Render for NotificationBalloons {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fit(window, cx);
        // Newest on top: the column lists them newest first, its bottom on the pane's.
        let balloons: Vec<AnyElement> = self.balloons.iter().rev().map(|balloon| self.render_balloon(balloon, window, cx)).collect();
        div()
            .absolute()
            .right(px(LAYOUT_GAP - SHADOW))
            .bottom(px(LAYOUT_GAP - SHADOW))
            .flex()
            .flex_col()
            .children(balloons)
            .child(self.mouse_listener(cx))
            .children(self.menu.render(window))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    use super::*;

    /// A window with a notification, over which the mouse opened its menu, and the button that closes it.
    fn with_menu_open(cx: &mut TestAppContext) -> (gpui::Entity<NotificationBalloons>, gpui::Point<Pixels>, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (balloons, mut cx) = cx.add_window_view(NotificationBalloons::new);
        balloons.update(&mut cx, |balloons, cx| {
            balloons.notify(Notification::new("test", "Large file", "It opens read-only.", NotificationType::Information), cx);
        });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        let bounds = balloons.read_with(&cx, |balloons, _| balloons.balloons[0].bounds.get());
        let center =
            |(x, y, width, height): (f32, f32, f32, f32)| bounds.origin + point(px(SHADOW + x + width / 2.), px(SHADOW + y + height / 2.));
        cx.simulate_mouse_move(bounds.center(), None, Modifiers::default());
        cx.simulate_mouse_move(center(more_button_bounds()), None, Modifiers::default());
        cx.simulate_click(center(more_button_bounds()), Modifiers::default());
        cx.run_until_parked_with_frame();
        assert_eq!(cx.windows().len(), 2, "the menu shows");
        let (own, menu) = (cx.update(|window, _| window.window_handle()), cx.windows());
        let menu = menu.into_iter().find(|window| *window != own).expect("the menu");
        menu.update(&mut cx, |_, window, _| window.activate_window()).ok();
        cx.run_until_parked_with_frame();
        (balloons, center(close_button_bounds()), cx)
    }

    /// The buttons work while the menu shows: the press closes the menu, the click the notification.
    #[gpui::test]
    fn the_close_button_works_under_an_open_menu(cx: &mut TestAppContext) {
        let (balloons, close, mut cx) = with_menu_open(cx);
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        cx.simulate_click(close, Modifiers::default());
        cx.advance_clock(Duration::from_millis(60));
        cx.run_until_parked_with_frame();
        assert!(balloons.read_with(cx, |balloons, _| balloons.is_empty()));
        assert_eq!(cx.windows().len(), 1);
    }

    /// `Disposer.register(myBalloon, popup)`.
    #[gpui::test]
    fn a_notification_takes_its_menu_with_it(cx: &mut TestAppContext) {
        let (balloons, _, mut cx) = with_menu_open(cx);
        let cx = &mut cx;
        let id = balloons.read_with(cx, |balloons, _| balloons.balloons[0].id);
        balloons.update(cx, |balloons, cx| balloons.fade_out(id, cx));
        for _ in 0..FADE_FRAMES + 1 {
            cx.advance_clock(FADE_CYCLE / FADE_FRAMES);
            cx.run_until_parked_with_frame();
        }
        assert!(balloons.read_with(cx, |balloons, _| balloons.is_empty()));
        assert_eq!(cx.windows().len(), 1, "the menu went with it");
    }

    /// The buttons stay while the mouse is over the balloon's place, though the menu is in front of it (`BalloonImpl.isInside`).
    #[gpui::test]
    fn buttons_show_through_the_menu(cx: &mut TestAppContext) {
        let (balloons, close, mut cx) = with_menu_open(cx);
        let cx = &mut cx;
        let seen =
            |cx: &mut VisualTestContext| balloons.read_with(cx, |balloons, _| (balloons.balloons[0].hovered, balloons.balloons[0].button));
        assert_eq!(seen(cx), (true, Some(ActionButton::More)));
        cx.simulate_event(MouseExitEvent { position: close, pressed_button: None, modifiers: Modifiers::default() });
        assert_eq!(seen(cx), (true, None), "it is on the menu now");
        let own = cx.update(|window, _| window.window_handle());
        let menu = cx.windows().into_iter().find(|window| *window != own).expect("the menu");
        let origin = |window: gpui::AnyWindowHandle, cx: &mut VisualTestContext| {
            window.update(cx, |_, window, _| window.bounds().origin).expect("a window")
        };
        let offset = origin(own, cx) - origin(menu, cx);
        let card = balloons.read_with(cx, |balloons, _| balloons.balloons[0].bounds.get()).inset(px(SHADOW));
        let corner = card.bottom_right() - point(px(4.), px(4.));
        let outside = [corner + point(px(20.), px(0.)), corner + point(px(0.), px(20.))];
        for (position, hovered) in [(corner, true), (outside[0], false), (corner, true), (outside[1], false)] {
            VisualTestContext::from_window(menu, cx).simulate_mouse_move(position + offset, None, Modifiers::default());
            assert_eq!(seen(cx), (hovered, None), "at {position:?}");
        }
    }

    /// "More" shows a popup menu under it (`NotificationsManagerImpl.showPopup`), whose actions let the notification expire.
    #[gpui::test]
    fn more_shows_the_other_actions(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (balloons, mut cx) = cx.add_window_view(NotificationBalloons::new);
        let cx = &mut cx;
        let pressed = Rc::new(std::cell::RefCell::new(Vec::new()));
        let action = |name: &'static str| {
            let pressed = pressed.clone();
            NotificationAction::expiring(name, move |_, _| pressed.borrow_mut().push(name))
        };
        let actions = vec![action("One"), action("Two"), action("Three"), action("Four")];
        balloons.update(cx, |balloons, cx| {
            let notification = Notification::new("test", "Title", "Text", NotificationType::Information);
            balloons.notify(Notification { actions, suggestion: true, ..notification }, cx);
        });
        cx.run_until_parked_with_frame();
        let card = balloons.read_with(cx, |balloons, _| balloons.balloons[0].bounds.get()).inset(px(SHADOW));
        let geometry = |balloons: &NotificationBalloons, window: &Window, cx: &App| {
            let geometry = layout(&balloons.balloons[0].notification, false, window, cx);
            geometry.actions.into_iter().find(|(item, ..)| matches!(item, ActionItem::More(_))).expect("the link")
        };
        let (_, x, y, width, height) = cx.update(|window, cx| geometry(balloons.read(cx), window, cx));
        cx.simulate_click(card.origin + point(px(x + width / 2.), px(y + height / 2.)), Modifiers::default());
        cx.run_until_parked_with_frame();
        assert!(balloons.read_with(cx, |balloons, _| balloons.menu.is_open()));
        cx.simulate_keystrokes("down down enter");
        cx.run_until_parked_with_frame();
        assert_eq!(*pressed.borrow(), ["Three"]);
        assert!(balloons.read_with(cx, |balloons, _| balloons.is_empty()), "it expired");
    }

    /// Without a menu, they go as the mouse leaves the window.
    #[gpui::test]
    fn buttons_go_with_the_mouse(cx: &mut TestAppContext) {
        let (balloons, close, mut cx) = with_menu_open(cx);
        let cx = &mut cx;
        balloons.update(cx, |balloons, cx| balloons.menu.close(cx));
        cx.run_until_parked_with_frame();
        cx.simulate_mouse_move(close, None, Modifiers::default());
        assert_eq!(balloons.read_with(cx, |balloons, _| balloons.balloons[0].button), Some(ActionButton::Close));
        cx.simulate_event(MouseExitEvent { position: close, pressed_button: None, modifiers: Modifiers::default() });
        assert!(!balloons.read_with(cx, |balloons, _| balloons.balloons[0].hovered));
    }

    /// What is shown from the oldest on: the title of each, and what the line under it says.
    fn shown(balloons: &gpui::Entity<NotificationBalloons>, cx: &mut VisualTestContext) -> Vec<(String, Option<String>)> {
        cx.update(|_, cx| {
            let balloons = &balloons.read(cx).balloons;
            let line = |balloon: &Balloon| balloon.folded.map(|folded| folded_text(folded, cx).to_string());
            balloons.iter().map(|balloon| (balloon.notification.title.to_string(), line(balloon))).collect()
        })
    }

    /// Raises notifications numbered from 1, a suggestion for each `s`.
    fn raise(kinds: &str, height: f32, cx: &mut TestAppContext) -> Vec<(String, Option<String>)> {
        let (balloons, mut cx) = cx.add_window_view(NotificationBalloons::new);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(400.), px(height)));
        for (index, kind) in kinds.chars().enumerate() {
            let notification = Notification::new("test", (index + 1).to_string(), "Text", NotificationType::Information);
            balloons.update(cx, |balloons, cx| balloons.notify(Notification { suggestion: kind == 's', ..notification }, cx));
        }
        cx.run_until_parked_with_frame();
        shown(&balloons, cx)
    }

    /// As the reference build folds them.
    #[gpui::test]
    fn older_notifications_fold_into_the_next_of_their_kind(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut check = |kinds: &str, expected: &[(&str, Option<&str>)]| {
            let shown = raise(kinds, 800., cx);
            let shown: Vec<_> = shown.iter().map(|(title, line)| (title.as_str(), line.as_deref())).collect();
            assert_eq!(shown, expected, "{kinds}");
        };
        check("ttt", &[("1", None), ("2", None), ("3", None)]);
        check("tttt", &[("2", Some("1 more notification")), ("3", None), ("4", None)]);
        check("tttttt", &[("4", Some("3 more notifications")), ("5", None), ("6", None)]);
        check("ttss", &[("1", None), ("2", None), ("4", Some("1 more suggestion"))]);
        check("ttsst", &[("2", Some("1 more notification")), ("4", Some("1 more suggestion")), ("5", None)]);
        check("ttstts", &[("4", Some("2 more notifications")), ("5", None), ("6", Some("1 more suggestion"))]);
        // The line has the name of what came, not of what gave way.
        check("ttts", &[("2", Some("1 more suggestion")), ("3", None), ("4", None)]);
    }

    /// `BalloonLayoutImpl.relayout`: the oldest go, with their line.
    #[gpui::test]
    fn a_small_window_shows_fewer(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let titles = |shown: Vec<(String, Option<String>)>| shown.into_iter().map(|(title, _)| title).collect::<Vec<_>>();
        let (balloons, mut window) = cx.add_window_view(NotificationBalloons::new);
        let window = &mut window;
        balloons.update(window, |balloons, cx| balloons.notify(Notification::new("test", "1", "Text", NotificationType::Information), cx));
        window.run_until_parked_with_frame();
        let one = balloons.read_with(window, |balloons, _| f32::from(balloons.balloons[0].bounds.get().size.height));
        let line = window.update(|_, cx| folded_height(cx)) - FOLDED_OVERLAP;
        let room = |balloons: f32, lines: f32| balloons * one + lines * line + 2. * WINDOW_INSET;
        assert_eq!(titles(raise("tttt", room(3., 1.), cx)), ["2", "3", "4"]);
        assert_eq!(titles(raise("tttt", room(3., 1.) - 1., cx)), ["3", "4"]);
        assert_eq!(titles(raise("ttt", room(1., 0.), cx)), ["3"]);
        assert!(raise("t", room(1., 0.) - 1., cx).is_empty());
    }

    /// `BalloonImpl.myHideOnCloseClick`, and Alt on the close button.
    #[gpui::test]
    fn clicks_that_close(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (balloons, mut cx) = cx.add_window_view(NotificationBalloons::new);
        let cx = &mut cx;
        let titles = |cx: &mut VisualTestContext| shown(&balloons, cx).into_iter().map(|(title, _)| title).collect::<String>();
        let raise = |cx: &mut VisualTestContext| {
            for title in ["1", "2", "3"] {
                balloons.update(cx, |balloons, cx| {
                    balloons.notify(Notification::new("test", title, "Text", NotificationType::Information), cx);
                });
            }
            cx.run_until_parked_with_frame();
        };
        raise(cx);
        // The close button of the balloon shown at `index`, to which the mouse goes.
        let close = |index: usize, cx: &mut VisualTestContext| {
            let bounds = balloons.read_with(cx, |balloons, _| balloons.balloons[index].bounds.get());
            let (x, y, width, height) = close_button_bounds();
            cx.simulate_mouse_move(bounds.center(), None, Modifiers::default());
            bounds.origin + point(px(SHADOW + x + width / 2.), px(SHADOW + y + height / 2.))
        };
        let all = titles(cx);
        let at = close(1, cx);
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        assert_eq!(titles(cx), all);
        // Shift closes it at the press, also on a button.
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::shift());
        cx.run_until_parked_with_frame();
        assert_eq!(titles(cx), format!("{}{}", &all[..1], &all[2..]));
        let at = close(0, cx);
        cx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::default());
        cx.run_until_parked_with_frame();
        assert_eq!(titles(cx), all[2..]);
        raise(cx);
        let at = close(0, cx);
        cx.simulate_click(at, Modifiers::alt());
        cx.run_until_parked_with_frame();
        assert_eq!(titles(cx), "");
    }

    /// `checkActionWidth`.
    #[gpui::test]
    fn two_long_actions_are_cut(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (_, mut cx) = cx.add_window_view(NotificationBalloons::new);
        let cx = &mut cx;
        let long = "An action whose text is much too long for it";
        let widths = |texts: [&'static str; 2], cx: &mut VisualTestContext| {
            let actions = texts.map(|text| NotificationAction::expiring(text, |_, _| {})).to_vec();
            let notification = Notification::new("test", "Title", "Text", NotificationType::Information);
            let notification = Notification { actions, suggestion: true, ..notification };
            cx.update(|window, cx| {
                let natural = [Button::width(texts[0], window, cx), LinkLabel::size(texts[1], false, window, cx).0];
                let actions = layout(&notification, false, window, cx).actions;
                (natural, [actions[0].3, actions[1].3], actions[1].1 + actions[1].3 - actions[0].1)
            })
        };
        let (natural, fitted, _) = widths(["One", "Two"], cx);
        assert_eq!(fitted, natural);
        let (natural, fitted, row) = widths([long, "Two"], cx);
        assert!(fitted[0] < natural[0] && fitted[1] == natural[1]);
        let (_, halves, wide) = widths([long, long], cx);
        assert!(halves[0] == halves[1] && wide > row, "past the end of the panel by the gap");
        // What is beside the button is cut alone if the button takes less than half.
        let (natural, fitted, same) = widths(["One", long], cx);
        assert!(fitted[0] == natural[0] && fitted[1] < natural[1]);
        assert_eq!(row, same);
    }

    #[gpui::test]
    fn a_middle_click_hides_the_line(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (balloons, mut cx) = cx.add_window_view(NotificationBalloons::new);
        let cx = &mut cx;
        for title in ["1", "2", "3", "4"] {
            balloons.update(cx, |balloons, cx| {
                balloons.notify(Notification::new("test", title, "Text", NotificationType::Information), cx);
            });
        }
        cx.run_until_parked_with_frame();
        let bounds = balloons.read_with(cx, |balloons, _| balloons.balloons[0].bounds.get());
        let line = point(bounds.center().x, bounds.bottom() + px(8.));
        cx.simulate_mouse_down(line, MouseButton::Middle, Modifiers::default());
        cx.run_until_parked_with_frame();
        let folded = shown(&balloons, cx).into_iter().map(|(_, line)| line).collect::<Vec<_>>();
        assert_eq!(folded, [None, None, None]);
    }

    #[gpui::test]
    fn a_whole_text_of_over_ten_lines_scrolls(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (balloons, mut cx) = cx.add_window_view(NotificationBalloons::new);
        let cx = &mut cx;
        let text = vec!["Line"; 14].join("<br>");
        balloons.update(cx, |balloons, cx| {
            balloons.notify(Notification::new("test", "Files changed", text, NotificationType::Information), cx);
        });
        let scrolled = |cx: &mut VisualTestContext| {
            cx.run_until_parked_with_frame();
            let bounds = balloons.read_with(cx, |balloons, _| balloons.balloons[0].bounds.get());
            let delta = gpui::ScrollDelta::Pixels(point(px(0.), px(-1000.)));
            cx.simulate_event(gpui::ScrollEvent { position: bounds.center(), delta, ..Default::default() });
            cx.run_until_parked_with_frame();
            balloons.read_with(cx, |balloons, _| -f32::from(balloons.balloons[0].scroll.offset().y))
        };
        // Shortened it stays at its first lines.
        assert_eq!(scrolled(cx), 0.);
        balloons.update(cx, |balloons, cx| balloons.expand_all(true, cx));
        let line = cx.update(|_, cx| content_height(1, cx.theme(), cx));
        assert_eq!(scrolled(cx), 4. * line);
    }
}
