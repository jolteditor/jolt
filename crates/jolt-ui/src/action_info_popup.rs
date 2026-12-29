// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/ActionInfoPanel.kt
// - platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/ActionInfoPopupGroup.kt
// - platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/PresentationAssistant.kt
// - platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/PresentationAssistantQuickSettingsButton.kt
// - platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/PresentationAssistantQuickSettingsGroup.kt

//! Large popups over the frame that tell an audience what was just done (the Presentation Assistant): its name, and its shortcut in one
//! or two keymaps, a popup each beside one another.
//!
//! They show without the focus, go to one of six places in the frame and fade out after a while, unless the mouse is over them. They can
//! be dragged elsewhere together. While the mouse is over them, a button after the last one has a menu for their size and place.

use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, EventEmitter, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _, Pixels, Point, Render, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, WeakEntity, Window, canvas, div, point, px, size,
};

use crate::list_popup::{ListEntry, ListItem, PopupChain};
use crate::popup_menu::ActionTexts;
use crate::popup_window::{PopupHost, bordered, content_border, root_border};
use crate::text_metrics::java_string_width;
use crate::window_mouse::PopupDrag;
use crate::{ActiveTheme as _, FontMetrics};

const BUNDLE: &str = "messages.IdeBundle";

/// From the frame's edges to the popups (`computeLocation`).
const MARGIN: f32 = 60.;
/// `FadeInOutAnimator`.
const FADE_FRAMES: u32 = 8;
const FADE_TIME: Duration = Duration::from_millis(100);
/// `PresentationAssistantQuickSettingsButton.scheduleHide`.
const BUTTON_STAYS: Duration = Duration::from_secs(2);

/// `PresentationAssistantPopupSize`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PopupSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl PopupSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    /// Its name's key in the bundle, which also tells the sizes apart in the menu.
    fn key(self) -> &'static str {
        match self {
            Self::Small => "presentation.assistant.configurable.size.small",
            Self::Medium => "presentation.assistant.configurable.size.medium",
            Self::Large => "presentation.assistant.configurable.size.large",
        }
    }

    pub fn name(self, cx: &App) -> SharedString {
        message(self.key(), cx)
    }

    fn appearance(self) -> Appearance {
        let medium = Appearance {
            title_font_size: 32.,
            subtitle_font_size: 13.,
            insets: (6., 16., 8.),
            space_between_popups: 12.,
            title_subtitle_gap: -2.,
            settings_button: 30.,
        };
        match self {
            Self::Small => Appearance {
                title_font_size: 22.,
                subtitle_font_size: 12.,
                insets: (6., 12., 6.),
                space_between_popups: 8.,
                title_subtitle_gap: 1.,
                settings_button: 25.,
            },
            Self::Medium => medium,
            Self::Large => Appearance { title_font_size: 40., subtitle_font_size: 14., settings_button: 34., ..medium },
        }
    }
}

/// `ActionInfoPopupGroup.Appearance`.
#[derive(Clone, Copy)]
struct Appearance {
    title_font_size: f32,
    subtitle_font_size: f32,
    /// `popupInsets`: the top's, the sides' and the bottom's.
    insets: (f32, f32, f32),
    space_between_popups: f32,
    /// Below 0 where the subtitle reaches into the title's line.
    title_subtitle_gap: f32,
    /// The width and height of the button with the menu.
    settings_button: f32,
}

/// `Appearance.subtitleHorizontalInset`, the same in each size.
const SUBTITLE_INSET: f32 = 2.;

/// `PresentationAssistantPopupAlignment`: the place in the frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    #[default]
    BottomCenter,
    BottomRight,
}

impl Alignment {
    pub const ALL: [Self; 6] = [Self::TopLeft, Self::TopCenter, Self::TopRight, Self::BottomLeft, Self::BottomCenter, Self::BottomRight];

    fn key(self) -> &'static str {
        match self {
            Self::TopLeft => "presentation.assistant.configurable.alignment.top.left",
            Self::TopCenter => "presentation.assistant.configurable.alignment.top.center",
            Self::TopRight => "presentation.assistant.configurable.alignment.top.right",
            Self::BottomLeft => "presentation.assistant.configurable.alignment.bottom.left",
            Self::BottomCenter => "presentation.assistant.configurable.alignment.bottom.center",
            Self::BottomRight => "presentation.assistant.configurable.alignment.bottom.right",
        }
    }

    pub fn name(self, cx: &App) -> SharedString {
        message(self.key(), cx)
    }

    /// `calculateNewAlignmentAfterDrag`: the corner of the frame that a popup's top left is closest to.
    fn after_drag(popup: Point<Pixels>, frame: Bounds<Pixels>) -> Self {
        let at = popup - frame.origin;
        match (at.x < frame.size.width / 2., at.y < frame.size.height / 2.) {
            (true, true) => Self::TopLeft,
            (true, false) => Self::BottomLeft,
            (false, true) => Self::TopRight,
            (false, false) => Self::BottomRight,
        }
    }

    /// Where a group `group` large goes in `frame`.
    fn origin(self, group: Size<Pixels>, frame: Bounds<Pixels>) -> Point<Pixels> {
        let margin = px(MARGIN);
        let x = match self {
            Self::TopLeft | Self::BottomLeft => margin,
            // Whole points, as `int`s are divided.
            Self::TopCenter | Self::BottomCenter => px((f32::from(frame.size.width - group.width) / 2.).trunc()),
            Self::TopRight | Self::BottomRight => frame.size.width - group.width - margin,
        };
        let y = match self {
            Self::TopLeft | Self::TopCenter | Self::TopRight => margin,
            _ => frame.size.height - group.height - margin,
        };
        frame.origin + point(x, y)
    }
}

fn message(key: &str, cx: &App) -> SharedString {
    ActionTexts::message(BUNDLE, key, &[], cx).unwrap_or_else(|| key.to_owned().into())
}

/// How the popups show, which the user can change in their menu and by dragging them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionInfoOptions {
    pub size: PopupSize,
    pub alignment: Alignment,
    /// How far from there they were dragged.
    pub delta: Option<(i32, i32)>,
    pub duration: Duration,
}

impl Default for ActionInfoOptions {
    fn default() -> Self {
        Self { size: Default::default(), alignment: Default::default(), delta: None, duration: Duration::from_secs(4) }
    }
}

/// What a popup says (`TextData`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActionInfo {
    pub title: SharedString,
    pub subtitle: Option<SharedString>,
}

impl ActionInfo {
    pub fn new(title: impl Into<SharedString>, subtitle: Option<SharedString>) -> Self {
        Self { title: title.into(), subtitle }
    }
}

pub enum ActionInfoEvent {
    /// The user has dragged the popups, or chosen another size or place in their menu.
    OptionsChanged(ActionInfoOptions),
    /// "Settings…" in their menu.
    SettingsChosen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Shown,
    FadingOut,
}

/// `PresentationAssistantTheme.BRIGHT`, the theme of all but "Light with Light Header".
#[derive(Clone, Copy)]
struct Colors {
    foreground: Hsla,
    background: Hsla,
    border: Hsla,
    keymap_label: Hsla,
}

impl Colors {
    fn new(cx: &App) -> Self {
        let theme = cx.theme();
        Self {
            foreground: theme.color_chain(&["PresentationAssistant.Bright.Popup.foreground", "Label.foreground"], 0xD1D3D9),
            background: theme.color_chain(&["PresentationAssistant.Bright.PopupBackground", "Notification.background"], 0x26282C),
            border: theme.color_chain(&["PresentationAssistant.Bright.Popup.border", "Borders.color"], 0x26282C),
            keymap_label: theme.color_chain(&["PresentationAssistant.Bright.keymapLabel", "Label.foreground"], 0xD1D3D9),
        }
    }
}

/// The popups' border (`setBorderColorIfNeeded`): on macOS a light theme leaves it to the popups' own, as one drawn by the content would
/// be cut off by the round corners.
fn border(cx: &App) -> Option<Hsla> {
    if cfg!(target_os = "macos") && !cx.theme().is_dark() { root_border(cx) } else { Some(Colors::new(cx).border) }
}

/// Where a popup's texts go in it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PanelLayout {
    /// The panel's size with the subtitle's line (`getFullSize`), which its place goes by.
    full: Size<f32>,
    /// Its size as it is.
    size: Size<f32>,
    title: FontMetrics,
    subtitle: FontMetrics,
    subtitle_top: f32,
}

impl PanelLayout {
    /// `ActionInfoPanel`'s grid: a line for each label, as wide as the wider one.
    fn new(info: &ActionInfo, has_subtitles: bool, look: Appearance, cx: &App) -> Self {
        let font = crate::fonts::ui_font(&cx.theme().ui_font_family);
        let bold = gpui::Font { weight: FontWeight::BOLD, ..font.clone() };
        let metrics = |size: f32, weight| FontMetrics::new(&font.family, px(size), weight, cx);
        let (title, subtitle) = (metrics(look.title_font_size, FontWeight::BOLD), metrics(look.subtitle_font_size, FontWeight::NORMAL));
        let title_width = f32::from(java_string_width(&info.title, &bold, px(look.title_font_size), cx));
        let text = info.subtitle.as_deref().unwrap_or(" ");
        let subtitle_width = f32::from(java_string_width(text, &font, px(look.subtitle_font_size), cx)) + 2. * SUBTITLE_INSET;
        let (top, side, bottom) = look.insets;
        let line = look.title_subtitle_gap + subtitle.height as f32;
        let width = |content: f32| content + 2. * side;
        let height = top + title.height as f32 + bottom;
        let full = size(width(title_width.max(subtitle_width)), height + line);
        let size = if has_subtitles { full } else { size(width(title_width), height) };
        Self { full, size, title, subtitle, subtitle_top: top + title.height as f32 + look.title_subtitle_gap }
    }
}

/// A popup's content (`ActionInfoPanel`).
struct Panel {
    index: usize,
    info: ActionInfo,
    layout: PanelLayout,
    look: Appearance,
    opacity: f32,
    group: WeakEntity<ActionInfoPopups>,
}

impl Panel {
    fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.opacity = opacity;
        cx.notify();
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let faded = !crate::popup_window::set_opacity(window, self.opacity);
        let (colors, layout, look) = (Colors::new(cx), self.layout, self.look);
        let family = cx.theme().ui_font_family.clone();
        let (top, side, _) = look.insets;
        let line = |text: SharedString, metrics: FontMetrics, line_top: f32, size: f32, color: Hsla| {
            let (top, height) = metrics.whole_line(line_top as i32 + metrics.ascent);
            div()
                .absolute()
                .whitespace_nowrap()
                .font(crate::fonts::ui_font(&family))
                .text_size(px(size))
                .top(top)
                .line_height(height)
                .text_color(color)
                .child(text)
        };
        let title = line(self.info.title.clone(), layout.title, top, look.title_font_size, colors.foreground)
            .font_weight(FontWeight::BOLD)
            .left(px(side));
        let subtitle = self.info.subtitle.clone().map(|text| {
            line(text, layout.subtitle, layout.subtitle_top, look.subtitle_font_size, colors.keymap_label).left(px(side + SUBTITLE_INSET))
        });
        let index = self.index;
        let tell = |tell: fn(&mut ActionInfoPopups, usize, Point<Pixels>, &Window, &mut Context<ActionInfoPopups>)| {
            let group = self.group.clone();
            move |at: Point<Pixels>, window: &Window, cx: &mut App| {
                group.update(cx, |group, cx| tell(group, index, at, window, cx)).ok();
            }
        };
        let (press, drag, hover) = (tell(ActionInfoPopups::pressed), tell(ActionInfoPopups::dragged), self.group.clone());
        let (drop, drop_out) = (self.group.clone(), self.group.clone());
        let content = div()
            .id("action-info")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(colors.background)
            .when(faded, |content| content.opacity(self.opacity))
            .child(title)
            .children(subtitle)
            .on_hover(move |over, _, cx| _ = hover.update(cx, |group, cx| group.set_hovered(index, *over, cx)))
            .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| press(event.position, window, cx))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| _ = drop.update(cx, |group, cx| group.dropped(cx)))
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| _ = drop_out.update(cx, |group, cx| group.dropped(cx)))
            // The mouse may be outside as the window comes after it.
            .child(canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase == gpui::DispatchPhase::Capture && event.pressed_button == Some(MouseButton::Left) {
                            drag(event.position, window, cx);
                        }
                    });
                },
            ));
        bordered(content_border(border(cx), cx), content)
    }
}

/// The button after the popups (`PresentationAssistantQuickSettingsButton`).
struct SettingsButton {
    /// Its width and height.
    side: f32,
    is_pressed: bool,
    group: WeakEntity<ActionInfoPopups>,
}

impl SettingsButton {
    fn released(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.is_pressed) {
            self.group.update(cx, |group, cx| group.show_menu(cx)).ok();
        }
    }
}

impl Render for SettingsButton {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const ICON: f32 = 26.;
        let at = crate::text_metrics::centered(self.side, ICON);
        let colors = Colors::new(cx);
        let hover = self.group.clone();
        let icon = crate::icon("actions/presentationAssistantSettings.svg").size(px(ICON)).tint(colors.keymap_label);
        let content = div()
            .id("action-info-settings")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(colors.background)
            .child(div().absolute().left(px(at)).top(px(at)).child(icon))
            .on_hover(move |over, _, cx| {
                hover.update(cx, |group, cx| if *over { group.acquire(cx) } else { group.release(cx) }).ok();
            })
            .on_any_mouse_down(cx.listener(|this, _, _, _| this.is_pressed = true));
        // `mouseReleased`: with any button, wherever the mouse is by then.
        let content = [MouseButton::Left, MouseButton::Middle, MouseButton::Right].into_iter().fold(content, |content, button| {
            content
                .on_mouse_up(button, cx.listener(|this, _, _, cx| this.released(cx)))
                .on_mouse_up_out(button, cx.listener(|this, _, _, cx| this.released(cx)))
        });
        bordered(content_border(border(cx), cx), content)
    }
}

/// The popups of a frame, which show one after another what was done.
pub struct ActionInfoPopups {
    options: ActionInfoOptions,
    shown: Option<Group>,
    /// The frame that they were shown in last, and where it is on the screen.
    owner: Option<AnyWindowHandle>,
    frame: Bounds<Pixels>,
    _activation: Subscription,
}

/// The popups that show now (`ActionInfoPopupGroup`).
struct Group {
    popups: Vec<(Entity<Panel>, PopupHost)>,
    phase: Phase,
    /// The popup the mouse is over.
    hovered: Option<usize>,
    drag: Option<(usize, PopupDrag, bool)>,
    /// The mouse, or the menu, keeps the button and with it the popups (`isSettingsButtonForcedToBeShown`), as IntelliJ has it before the
    /// first time.
    button_is_held: bool,
    /// `forcedToBeShown`.
    stays: bool,
    button: Option<PopupHost>,
    /// How many ask for the button to show (`shownStateRequestCount`).
    requests: usize,
    menu: Option<PopupChain>,
    hide: Option<Task<()>>,
    hide_button: Option<Task<()>>,
}

impl EventEmitter<ActionInfoEvent> for ActionInfoPopups {}

impl ActionInfoPopups {
    pub fn new(options: ActionInfoOptions, cx: &mut Context<Self>) -> Self {
        // `windowDeactivated` with no window of ours in its place: they would stay on top of the other application on macOS.
        let activation = cx.observe_global::<crate::application_activation::ApplicationActivation>(|this, cx| {
            if cfg!(target_os = "macos") && !crate::application_activation::ApplicationActivation::is_active(cx) {
                this.close(cx);
            }
        });
        Self { options, shown: None, owner: None, frame: Default::default(), _activation: activation }
    }

    pub fn options(&self) -> ActionInfoOptions {
        self.options
    }

    /// Shows `infos` over the frame `window`, in the popups that show already where there are as many (`canBeReused`).
    pub fn show(&mut self, infos: Vec<ActionInfo>, window: &Window, cx: &mut Context<Self>) {
        (self.owner, self.frame) = (Some(window.window_handle()), window.bounds());
        self.show_infos(infos, cx);
    }

    fn show_infos(&mut self, infos: Vec<ActionInfo>, cx: &mut Context<Self>) {
        let has_subtitles = infos.iter().any(|info| info.subtitle.is_some());
        let look = self.options.size.appearance();
        let layouts: Vec<_> = infos.iter().map(|info| PanelLayout::new(info, has_subtitles, look, cx)).collect();
        let reused = self.shown.as_ref().filter(|group| group.popups.len() == infos.len() && group.phase == Phase::Shown);
        if let Some(group) = reused {
            for ((panel, _), (info, layout)) in group.popups.iter().zip(infos.into_iter().zip(layouts)) {
                panel.update(cx, |panel, cx| {
                    (panel.info, panel.layout) = (info, layout);
                    cx.notify();
                });
            }
            self.place(None, cx);
            return self.hide_later(cx);
        }
        self.close(cx);
        if infos.is_empty() {
            return;
        }
        let group = cx.weak_entity();
        let panels = infos.into_iter().zip(&layouts).enumerate().map(|(index, (info, &layout))| Panel {
            index,
            info,
            layout,
            look,
            opacity: 1.,
            group: group.clone(),
        });
        let panels: Vec<_> = panels.collect();
        let places = self.places(&layouts);
        let popups = panels.into_iter().zip(places).map(|(panel, bounds)| {
            let panel = cx.new(|_| panel);
            (panel.clone(), PopupHost::open_with_border(panel, bounds, border(cx), self.owner, cx))
        });
        self.shown = Some(Group {
            popups: popups.collect(),
            phase: Phase::Shown,
            hovered: None,
            drag: None,
            button_is_held: true,
            stays: false,
            button: None,
            requests: 0,
            menu: None,
            hide: None,
            hide_button: None,
        });
        self.hide_later(cx);
    }

    /// Whether popups show that don't fade out yet.
    pub fn is_shown(&self) -> bool {
        self.shown.as_ref().is_some_and(|group| group.phase == Phase::Shown)
    }

    /// Takes them away at once.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        let Some(group) = self.shown.take() else { return };
        if let Some(menu) = group.menu {
            // It tells this that it has closed.
            cx.defer(move |cx| menu.close(cx));
        }
        for host in group.popups.iter().map(|(_, host)| host).chain(&group.button) {
            host.close(cx);
        }
    }

    /// `refreshPresentedPopupIfNeeded` and `followAlignment`: popups that show go to another place, and show anew in another size.
    pub fn set_options(&mut self, options: ActionInfoOptions, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.options, options);
        let Some(group) = self.shown.as_ref().filter(|_| before != options) else { return };
        if (before.size, before.duration) == (options.size, options.duration) {
            self.update_frame(cx);
            return self.place(None, cx);
        }
        if group.phase == Phase::Shown {
            let infos = group.popups.iter().map(|(panel, _)| panel.read(cx).info.clone()).collect();
            self.close(cx);
            self.update_frame(cx);
            self.show_infos(infos, cx);
        }
    }

    /// `ideFrameScreenBounds`: the frame may have moved since.
    fn update_frame(&mut self, cx: &mut Context<Self>) {
        if let Some(Ok(frame)) = self.owner.map(|owner| owner.update(cx, |_, window, _| window.bounds())) {
            self.frame = frame;
        }
    }

    /// The size of all popups and what is between them (`popupGroupSize`).
    fn group_size(&self, layouts: &[PanelLayout]) -> Size<Pixels> {
        let gaps = self.options.size.appearance().space_between_popups * layouts.len().saturating_sub(1) as f32;
        size(
            px(layouts.iter().map(|layout| layout.full.width).sum::<f32>() + gaps),
            px(layouts.first().map_or(0., |layout| layout.full.height)),
        )
    }

    fn delta(&self) -> Point<Pixels> {
        let (x, y) = self.options.delta.unwrap_or_default();
        point(px(x as f32), px(y as f32))
    }

    /// `computeLocation` for each popup.
    fn places(&self, layouts: &[PanelLayout]) -> Vec<Bounds<Pixels>> {
        let gap = self.options.size.appearance().space_between_popups;
        let mut origin = self.options.alignment.origin(self.group_size(layouts), self.frame) + self.delta();
        let place = |layout: &PanelLayout| {
            let bounds = Bounds::new(origin, layout.size.map(px));
            origin.x += px(layout.full.width + gap);
            bounds
        };
        layouts.iter().map(place).collect()
    }

    fn layouts(&self, cx: &App) -> Vec<PanelLayout> {
        self.shown.iter().flat_map(|group| &group.popups).map(|(panel, _)| panel.read(cx).layout).collect()
    }

    /// `updatePopupsBounds`: each popup but the one that is dragged.
    fn place(&mut self, but: Option<usize>, cx: &mut Context<Self>) {
        let places = self.places(&self.layouts(cx));
        let Some(group) = &self.shown else { return };
        for (index, ((_, host), bounds)) in group.popups.iter().zip(places).enumerate() {
            if but != Some(index) {
                host.place(bounds, cx);
            }
        }
        self.hide_button(cx);
        self.show_again(cx);
    }

    /// `showFinalAnimationFrame`: whole again, if they were fading.
    fn show_again(&mut self, cx: &mut Context<Self>) {
        let Some(group) = self.shown.as_mut().filter(|group| group.phase != Phase::Shown) else { return };
        (group.phase, group.hide) = (Phase::Shown, None);
        for (panel, _) in &group.popups {
            panel.update(cx, |panel, cx| panel.set_opacity(1., cx));
        }
    }

    /// `resetHideAlarm`.
    fn hide_later(&mut self, cx: &mut Context<Self>) {
        let duration = self.options.duration;
        let Some(group) = &mut self.shown else { return };
        group.hide = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let started = this.update(cx, |this, _| match &mut this.shown {
                Some(group) if group.phase == Phase::Shown => {
                    group.phase = Phase::FadingOut;
                    true
                }
                _ => false,
            });
            if !started.unwrap_or(false) {
                return;
            }
            for left in (0..FADE_FRAMES).rev() {
                cx.background_executor().timer(FADE_TIME / FADE_FRAMES).await;
                let faded = this.update(cx, |this, cx| {
                    for (panel, _) in this.shown.iter().flat_map(|group| &group.popups) {
                        panel.update(cx, |panel, cx| panel.set_opacity(left as f32 / FADE_FRAMES as f32, cx));
                    }
                });
                if faded.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| this.close(cx)).ok();
        }));
    }

    /// The popups that asked for something may have been replaced since.
    fn set_hovered(&mut self, index: usize, over: bool, cx: &mut Context<Self>) {
        let Some(group) = &mut self.shown else { return };
        if !over && group.hovered != Some(index) {
            return;
        }
        let was = group.hovered.is_some();
        group.hovered = over.then_some(index);
        match (was, over) {
            (false, true) => self.acquire(cx),
            (true, false) => self.release(cx),
            _ => {}
        }
        self.update_stays(cx);
    }

    /// `updateForcedToBeShown`.
    fn update_stays(&mut self, cx: &mut Context<Self>) {
        let Some(group) = &mut self.shown else { return };
        let stays = group.hovered.is_some() || group.button_is_held;
        if std::mem::replace(&mut group.stays, stays) == stays {
            return;
        }
        if stays && group.phase == Phase::Shown {
            group.hide = None;
        } else if !stays && group.phase == Phase::Shown {
            self.hide_later(cx);
        }
    }

    /// `acquireShownStateRequest`.
    fn acquire(&mut self, cx: &mut Context<Self>) {
        let Some(group) = &mut self.shown else { return };
        group.requests += 1;
        group.hide_button = None;
        group.button_is_held = true;
        if group.button.is_none()
            && let Some((_, last)) = group.popups.last()
        {
            let look = self.options.size.appearance();
            let last = last.bounds();
            let bounds = Bounds::new(
                point(last.right() + px(look.space_between_popups), last.top()),
                size(px(look.settings_button), px(look.settings_button)),
            );
            let button = SettingsButton { side: look.settings_button, is_pressed: false, group: cx.weak_entity() };
            let (button, border) = (cx.new(|_| button), border(cx));
            group.button = Some(PopupHost::open_with_border(button, bounds, border, self.owner, cx));
        }
        self.update_stays(cx);
    }

    /// `releaseShownStateRequest`.
    fn release(&mut self, cx: &mut Context<Self>) {
        let Some(group) = self.shown.as_mut().filter(|group| group.requests > 0) else { return };
        group.requests -= 1;
        if group.requests == 0 {
            group.button_is_held = false;
            group.hide_button = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(BUTTON_STAYS).await;
                this.update(cx, |this, cx| this.hide_button(cx)).ok();
            }));
        }
        self.update_stays(cx);
    }

    /// `hidePopup`.
    fn hide_button(&mut self, cx: &mut Context<Self>) {
        let Some(group) = &mut self.shown else { return };
        let Some(button) = group.button.take() else { return };
        button.close(cx);
        (group.requests, group.button_is_held) = (0, false);
        self.update_stays(cx);
    }

    fn pressed(&mut self, index: usize, at: Point<Pixels>, window: &Window, _: &mut Context<Self>) {
        if let Some(group) = &mut self.shown
            && let Some((_, host)) = group.popups.get(index)
        {
            group.drag = Some((index, PopupDrag::start(at, host.bounds().origin, window), false));
        }
    }

    /// The other popups go along with the one that is dragged (`updateDelta`).
    fn dragged(&mut self, index: usize, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(group) = &mut self.shown else { return };
        let Some((_, drag, moved)) = group.drag.as_mut().filter(|(dragged, ..)| *dragged == index) else { return };
        let Some((_, host)) = group.popups.get(index) else { return };
        let Some(origin) = drag.origin(at, host.bounds().origin, window) else { return };
        if origin == host.bounds().origin {
            return;
        }
        *moved = true;
        host.place(Bounds { origin, ..host.bounds() }, cx);
        self.update_frame(cx);
        self.options.alignment = Alignment::after_drag(origin, self.frame);
        self.options.delta = None;
        let plain = self.places(&self.layouts(cx))[index].origin;
        self.set_delta(origin - plain);
        self.place(Some(index), cx);
    }

    /// `applyDeltaToConfiguration`.
    fn set_delta(&mut self, delta: Point<Pixels>) {
        self.options.delta = Some((f32::from(delta.x) as i32, f32::from(delta.y) as i32));
    }

    /// The end of a drag moves them into the frame (`validateAndFixLocationDelta`).
    fn dropped(&mut self, cx: &mut Context<Self>) {
        let Some((.., true)) = self.shown.as_mut().and_then(|group| group.drag.take()) else { return };
        let group = self.group_size(&self.layouts(cx));
        let plain = self.options.alignment.origin(group, self.frame);
        let before = Bounds::new(plain + self.delta(), group);
        let mut fitted = before;
        crate::help_tooltip::move_to_fit(&mut fitted, self.frame);
        if fitted != before {
            self.set_delta(fitted.origin - plain);
        }
        self.place(None, cx);
        cx.emit(ActionInfoEvent::OptionsChanged(self.options));
    }

    /// `showSettingsPopup`: the button's menu under it, which keeps it there.
    fn show_menu(&mut self, cx: &mut Context<Self>) {
        let Some(bounds) = self.shown.as_ref().and_then(|group| group.button.as_ref()).map(PopupHost::bounds) else { return };
        let Some(owner) = self.owner else { return };
        self.acquire(cx);
        let gap = px(self.options.size.appearance().space_between_popups);
        let origin = point(bounds.left(), bounds.bottom() + gap);
        let (this, entries, closed) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let entries =
            move |group: Option<&str>, cx: &App| entries.read_with(cx, |this, cx| this.menu_entries(group, cx)).unwrap_or_default();
        let perform = move |id: SharedString, cx: &mut App| _ = this.update(cx, |this, cx| this.choose(&id, cx));
        let closed = move |cx: &mut App| _ = closed.update(cx, |this, cx| this.menu_closed(cx));
        // `asHtml`: spaces before a line don't count.
        let ad = message("presentation.assistant.quick.settings.ad", cx).split('\n').map(str::trim).collect::<Vec<_>>().join("\n").into();
        let popups = cx.entity();
        cx.defer(move |cx| {
            let menu = owner
                .update(cx, |_, window, cx| PopupChain::open_groups_with_ad(ad, entries, move |_, _| origin, window, perform, closed, cx));
            popups.update(cx, |this, _| {
                if let Some((group, menu)) = this.shown.as_mut().zip(menu.ok()) {
                    group.menu = Some(menu);
                }
            });
        });
    }

    fn menu_closed(&mut self, cx: &mut Context<Self>) {
        if let Some(group) = self.shown.as_mut() {
            group.menu = None;
        }
        self.release(cx);
    }

    /// `PresentationAssistantQuickSettingsGroup`.
    fn menu_entries(&self, group: Option<&str>, cx: &App) -> Vec<ListEntry> {
        let toggle = |key: &'static str, on: bool| ListEntry::Item(ListItem::new(key, message(key, cx)).toggle(on));
        let step = |key: &'static str| ListEntry::Item(ListItem::new(key, message(key, cx)).submenu(true));
        match group {
            Some(SIZES) => PopupSize::ALL.map(|size| toggle(size.key(), size == self.options.size)).into(),
            Some(_) => {
                let current = Some(self.options.alignment).filter(|_| self.options.delta.is_none());
                Alignment::ALL.map(|alignment| toggle(alignment.key(), Some(alignment) == current)).into()
            }
            None => {
                vec![step(SIZES), step(POSITIONS), ListEntry::Separator, ListEntry::Item(ListItem::new(SETTINGS, message(SETTINGS, cx)))]
            }
        }
    }

    fn choose(&mut self, id: &str, cx: &mut Context<Self>) {
        if id == SETTINGS {
            return cx.emit(ActionInfoEvent::SettingsChosen);
        }
        let mut options = self.options;
        if let Some(size) = PopupSize::ALL.into_iter().find(|size| size.key() == id) {
            options.size = size;
        } else if let Some(alignment) = Alignment::ALL.into_iter().find(|alignment| alignment.key() == id) {
            (options.alignment, options.delta) = (alignment, None);
        }
        self.set_options(options, cx);
        cx.emit(ActionInfoEvent::OptionsChanged(options));
    }
}

const SIZES: &str = "presentation.assistant.quick.settings.size.group";
const POSITIONS: &str = "presentation.assistant.quick.settings.position.group";
const SETTINGS: &str = "presentation.assistant.quick.settings.settings";

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Frame;

    impl Render for Frame {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// It is at the corner of each new window at first.
    fn mouse_away(cx: &mut TestAppContext) {
        for window in cx.windows() {
            VisualTestContext::from_window(window, cx).simulate_mouse_move(point(px(-9.), px(-9.)), None, Modifiers::default());
        }
    }

    type Changes = Rc<RefCell<Vec<ActionInfoOptions>>>;

    fn shown(infos: &[ActionInfo], cx: &mut TestAppContext) -> (Entity<ActionInfoPopups>, AnyWindowHandle, Changes) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (_, mut frame) = cx.add_window_view(|_, _| Frame);
        frame.simulate_resize(size(px(1400.), px(1000.)));
        let changes: Changes = Default::default();
        let (heard, infos) = (changes.clone(), infos.to_vec());
        let (popups, handle) = frame.update(|window, cx| {
            let popups = cx.new(|cx| ActionInfoPopups::new(Default::default(), cx));
            cx.subscribe(&popups, move |_, event: &ActionInfoEvent, _| {
                if let ActionInfoEvent::OptionsChanged(options) = event {
                    heard.borrow_mut().push(*options);
                }
            })
            .detach();
            popups.update(cx, |popups, cx| popups.show(infos, window, cx));
            (popups, window.window_handle())
        });
        frame.run_until_parked();
        mouse_away(cx);
        popups.update(cx, |this, cx| this.hide_button(cx));
        cx.run_until_parked();
        (popups, handle, changes)
    }

    fn places(popups: &Entity<ActionInfoPopups>, cx: &TestAppContext) -> Vec<Bounds<Pixels>> {
        popups.read_with(cx, |this, _| this.shown.iter().flat_map(|group| &group.popups).map(|(_, host)| host.bounds()).collect())
    }

    /// What it does, with a shortcut.
    fn two() -> [ActionInfo; 2] {
        [ActionInfo::new("Go to Line", None), ActionInfo::new("⌘L", Some("macOS".into()))]
    }

    #[gpui::test]
    fn they_go_to_six_places_beside_one_another(cx: &mut TestAppContext) {
        let (popups, _, _) = shown(&two(), cx);
        let frame = popups.read_with(cx, |this, _| this.frame);
        for alignment in Alignment::ALL {
            popups.update(cx, |this, cx| this.set_options(ActionInfoOptions { alignment, ..this.options }, cx));
            let [first, second] = places(&popups, cx)[..] else { panic!("two popups") };
            assert_eq!(second.left() - first.right(), px(12.));
            assert_eq!((first.top(), first.size.height), (second.top(), second.size.height));
            let left = first.left() - frame.left();
            let right = frame.right() - second.right();
            match alignment {
                Alignment::TopLeft | Alignment::BottomLeft => assert_eq!(left, px(60.)),
                Alignment::TopCenter | Alignment::BottomCenter => assert!((left - right).abs() <= px(1.)),
                Alignment::TopRight | Alignment::BottomRight => assert_eq!(right, px(60.)),
            }
            match alignment {
                Alignment::TopLeft | Alignment::TopCenter | Alignment::TopRight => assert_eq!(first.top() - frame.top(), px(60.)),
                _ => assert_eq!(frame.bottom() - first.bottom(), px(60.)),
            }
        }
    }

    #[gpui::test]
    fn they_fade_out_unless_the_mouse_is_over_them(cx: &mut TestAppContext) {
        let (popups, _, _) = shown(&two(), cx);
        let count = |cx: &TestAppContext| places(&popups, cx).len();
        // One more thing that is done has them stay as long again, in the same windows.
        cx.advance_clock(Duration::from_millis(3900));
        let before = cx.windows().len();
        popups.update(cx, |this, cx| this.show_infos(two().into(), cx));
        cx.advance_clock(Duration::from_millis(3900));
        cx.run_until_parked();
        assert_eq!((count(cx), cx.windows().len()), (2, before));
        // The mouse over one keeps them, and shows the button; both go some time after it has left.
        popups.update(cx, |this, cx| this.set_hovered(1, true, cx));
        cx.run_until_parked();
        mouse_away(cx);
        cx.advance_clock(Duration::from_secs(20));
        cx.run_until_parked();
        assert_eq!((count(cx), cx.windows().len()), (2, before + 1));
        popups.update(cx, |this, cx| this.set_hovered(1, false, cx));
        cx.advance_clock(Duration::from_millis(2100));
        cx.run_until_parked();
        assert_eq!((count(cx), cx.windows().len()), (2, before));
        cx.advance_clock(Duration::from_millis(1950));
        cx.run_until_parked();
        assert_eq!(count(cx), 2, "they are fading");
        cx.advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!((count(cx), cx.windows().len()), (0, before - 2));
    }

    #[gpui::test]
    fn a_drag_moves_them_together_and_back_into_the_frame(cx: &mut TestAppContext) {
        let (popups, _, changes) = shown(&two(), cx);
        let before = places(&popups, cx);
        let window = popups.read_with(cx, |this, _| this.shown.as_ref().expect("they show").popups[1].1.window()).expect("it is open");
        let mut window = VisualTestContext::from_window(window, cx);
        // The popup stays where it is for the test's windows, so the mouse is where it was pressed and as far off as it moves.
        window.simulate_mouse_down(point(px(10.), px(10.)), MouseButton::Left, Modifiers::default());
        window.simulate_mouse_move(point(px(-90.), px(-190.)), MouseButton::Left, Modifiers::default());
        window.run_until_parked();
        let moved = places(&popups, cx);
        let by = |index: usize| moved[index].origin - before[index].origin;
        assert_eq!((by(0), by(1)), (point(px(-100.), px(-200.)), point(px(-100.), px(-200.))));
        assert!(changes.borrow().is_empty(), "it is told at the end");
        window.simulate_mouse_up(point(px(10.), px(10.)), MouseButton::Left, Modifiers::default());
        assert_eq!(places(&popups, cx), moved);
        let options = changes.borrow_mut().pop().expect("the place has changed");
        assert_eq!(options.alignment, if moved[1].left() < px(700.) { Alignment::BottomLeft } else { Alignment::BottomRight });
        assert!(options.delta.is_some());
        // Dropped outside of the frame, they go back in.
        window.simulate_mouse_down(point(px(10.), px(10.)), MouseButton::Left, Modifiers::default());
        window.simulate_mouse_move(point(px(-3000.), px(-3000.)), MouseButton::Left, Modifiers::default());
        window.simulate_mouse_up(point(px(10.), px(10.)), MouseButton::Left, Modifiers::default());
        window.run_until_parked();
        let frame = popups.read_with(cx, |this, _| this.frame);
        assert_eq!(places(&popups, cx)[0].origin, frame.origin);
        assert_eq!(changes.borrow()[0].alignment, Alignment::TopLeft);
        assert_eq!(changes.borrow()[0].delta, Some((-60, -60)));
    }

    #[gpui::test]
    fn the_menu_changes_their_size_and_place(cx: &mut TestAppContext) {
        let (popups, _, changes) = shown(&two(), cx);
        popups.update(cx, |this, cx| this.set_hovered(0, true, cx));
        cx.run_until_parked();
        let button =
            popups.read_with(cx, |this, _| this.shown.as_ref().and_then(|group| group.button.as_ref()?.window())).expect("a button");
        let last = places(&popups, cx)[1];
        let bounds = popups.read_with(cx, |this, _| this.shown.as_ref().and_then(|group| Some(group.button.as_ref()?.bounds())));
        assert_eq!(bounds, Some(Bounds::new(point(last.right() + px(12.), last.top()), size(px(30.), px(30.)))));
        let mut button = VisualTestContext::from_window(button, cx);
        button.simulate_click(point(px(15.), px(15.)), Modifiers::default());
        button.run_until_parked();
        assert!(popups.read_with(cx, |this, _| this.shown.as_ref().is_some_and(|group| group.menu.is_some())));
        let entries = |group: Option<&str>, cx: &TestAppContext| popups.read_with(cx, |this, cx| this.menu_entries(group, cx).len());
        assert_eq!((entries(None, cx), entries(Some(SIZES), cx), entries(Some(POSITIONS), cx)), (4, 3, 6));
        popups.update(cx, |this, cx| this.choose(PopupSize::Large.key(), cx));
        popups.update(cx, |this, cx| this.choose(Alignment::TopRight.key(), cx));
        cx.run_until_parked();
        let [_, second] = places(&popups, cx)[..] else { panic!("two popups") };
        assert!(second.size.height > last.size.height);
        let frame = popups.read_with(cx, |this, _| this.frame);
        assert_eq!(second.top_right(), frame.top_right() + point(px(-60.), px(60.)));
        let told: Vec<_> = changes.borrow().iter().map(|options| (options.size, options.alignment)).collect();
        assert_eq!(told, [(PopupSize::Large, Alignment::BottomCenter), (PopupSize::Large, Alignment::TopRight)]);
    }
}
