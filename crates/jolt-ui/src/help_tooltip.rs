// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ide/HelpTooltip.kt
// - platform/platform-api/src/com/intellij/ide/HelpTooltipManager.java
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java
// - platform/platform-impl/src/com/intellij/ide/IdeTooltipManager.kt

//! The tooltip that shows once the mouse rests on a component (`HelpTooltip`): a title with its shortcut, a description and a
//! link, in a window of its own.

use crate::documentation_pane::{HtmlLabel, PlacedLabel};
use crate::popup_window::PopupCornerType;
use crate::wrapped_text::{self, Run};
use crate::{ActiveTheme, Insets};
use gpui::{
    App, AppContext as _, Bounds, Context, ElementId, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement, Pixels, Point,
    SharedString, StatefulInteractiveElement, Styled, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions,
    canvas, div, point, px, size,
};
use std::time::Duration;

// registry.properties: the delay before a help tooltip shows when its owner set none
// (`myInitialDelay == -1`), and again when the pointer moves over the owner once it has shown
// or hidden.
const INITIAL_RESHOW_DELAY: Duration = Duration::from_millis(500);
const RESHOW_DELAY: Duration = Duration::from_millis(500);
// ide.tooltip.initialDelay.highlighter: the delay before it hides when its owner set none.
const HIDE_DELAY: Duration = Duration::from_millis(150);
/// `ide.tooltip.initialDelay.highlighter`, after which `FontDiffPopup` hides.
const PANEL_HIDE_DELAY: Duration = Duration::from_millis(500);
// ide.helptooltip.regular.dismissDelay
const DISMISS_DELAY: Duration = Duration::from_millis(10000);
// ide.helptooltip.full.dismissDelay
const MULTILINE_DISMISS_DELAY: Duration = Duration::from_millis(30000);

/// Where a tooltip shows relative to its owner (`HelpTooltip.Alignment`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    Right,
    Left,
    Top,
    Bottom,
    /// Above a context help icon, starting 40 pixels before it.
    HelpButton,
    /// Below the point where the pointer entered the owner, the default.
    #[default]
    Cursor,
}

impl Alignment {
    /// The tooltip's location in its owner (`getPointFor`), shifted by the theme's
    /// `HelpTooltip.xOffset` and `yOffset`.
    fn point_for(self, owner: gpui::Size<Pixels>, popup: gpui::Size<Pixels>, mouse: Point<Pixels>, cx: &App) -> Point<Pixels> {
        let theme = cx.theme();
        let x_offset = px(theme.int("HelpTooltip.xOffset", 0) as f32);
        let y_offset = px(theme.int("HelpTooltip.yOffset", 0) as f32);
        let gap = px(5.);
        match self {
            Alignment::Right => point(owner.width + gap - x_offset, px(1.) + y_offset),
            Alignment::Left => point(-popup.width - gap + x_offset, px(1.) + y_offset),
            Alignment::Top => point(px(1.) + x_offset, -gap - popup.height + y_offset),
            Alignment::Bottom => point(px(1.) + x_offset, gap + owner.height - y_offset),
            Alignment::HelpButton => point(x_offset - px(40.), y_offset - px(6.) - popup.height),
            Alignment::Cursor => point(mouse.x, mouse.y + px(theme.int("HelpTooltip.mouseCursorOffset", 20) as f32)),
        }
    }
}

/// A tooltip with a title and an optional shortcut, shown when the pointer rests on its owner
/// (`HelpTooltip`). Build it, then [`install_on`](Self::install_on) an element.
#[derive(Clone)]
pub struct HelpTooltip {
    title: SharedString,
    /// A title that depends on where in its owner the pointer is.
    title_at: Option<TitleAt>,
    /// See [`Self::known_after_entering`].
    known_after_entering: bool,
    /// See [`Self::not_html`].
    not_html: bool,
    shortcut: Option<SharedString>,
    /// The shortcut is a gray remark instead.
    remark: bool,
    /// See [`Self::appendix`].
    appendix: Option<SharedString>,
    description: Option<SharedString>,
    link: Option<TooltipLink>,
    panel: Option<PanelOf>,
    alignment: Alignment,
    initial_delay: Duration,
    hide_delay: Duration,
    never_hides: bool,
    /// See [`Self::ends_with_press`].
    ends_with_press: bool,
    /// See [`Self::renewed`].
    renewal: usize,
}

/// A popup's content that shows in place of a tooltip's.
#[derive(Clone)]
pub struct PopupPanel {
    pub size: gpui::Size<Pixels>,
    pub render: std::rc::Rc<dyn Fn(&mut Window, &mut App) -> gpui::AnyElement>,
}

/// Makes the panel as the popup opens, or none for no popup.
type PanelOf = std::rc::Rc<dyn Fn(&mut Window, &mut App) -> Option<PopupPanel>>;

/// The title for a point in the owner, or none where it has no tooltip (`JComponent.getToolTipText(MouseEvent)`).
pub type TitleAt = std::rc::Rc<dyn Fn(Point<Pixels>, &App) -> Option<SharedString>>;

impl HelpTooltip {
    /// A component's own tooltip text (`setToolTipText`, shown by `HelpTooltipManager`), by the place of the pointer. Once the
    /// pointer rests on a part with another text, that one shows.
    pub fn by_place(title_at: impl Fn(Point<Pixels>, &App) -> Option<SharedString> + 'static) -> Self {
        Self { title_at: Some(std::rc::Rc::new(title_at)), ..Self::new("") }
    }

    /// The tooltip with the pointer at `mouse` in its owner.
    fn at(&self, mouse: Point<Pixels>, cx: &App) -> Option<std::borrow::Cow<'_, Self>> {
        match &self.title_at {
            Some(title_at) => title_at(mouse, cx).map(|title| std::borrow::Cow::Owned(Self { title, title_at: None, ..self.clone() })),
            None => Some(std::borrow::Cow::Borrowed(self)),
        }
    }

    /// The same with this one's title wherever the pointer is.
    pub fn of_component(self) -> Self {
        let title = self.title.clone();
        Self { title_at: Some(std::rc::Rc::new(move |_, _| Some(title.clone()))), ..self }
    }

    /// For a component that only knows its text once it has heard of the mouse itself: each move then starts the wait again, as
    /// it does over a part with a text after one without.
    pub fn known_after_entering(mut self) -> Self {
        self.known_after_entering = true;
        self
    }

    /// One in place of that with another `renewal` (`installOn` over another tooltip): that one hides, or doesn't show any more,
    /// and this one waits until the mouse moves.
    pub fn renewed(mut self, renewal: usize) -> Self {
        self.renewal = renewal;
        self
    }

    /// The title is shown as it is, also if it looks like HTML.
    pub fn not_html(mut self) -> Self {
        self.not_html = true;
        self
    }

    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            title_at: None,
            known_after_entering: false,
            not_html: false,
            shortcut: None,
            remark: false,
            appendix: None,
            description: None,
            link: None,
            panel: None,
            alignment: Alignment::Cursor,
            initial_delay: INITIAL_RESHOW_DELAY,
            hide_delay: HIDE_DELAY,
            never_hides: false,
            ends_with_press: false,
            renewal: 0,
        }
    }

    /// Its first line.
    pub fn title_text(&self) -> SharedString {
        self.title.clone()
    }

    /// An action button's tooltip (`ActionButton.updateToolTipText`): the action's text at
    /// `place` and its first keyboard shortcut.
    pub fn for_action(id: &str, place: Option<&str>, cx: &App) -> Self {
        let title = crate::popup_menu::ActionTexts::text(id, place, cx).unwrap_or_default();
        Self::new(title).shortcut(crate::popup_menu::ActionShortcuts::text(id, cx))
    }

    /// A popup with a panel of its owner's, which shows and hides as a tooltip does (`FontDiffPopup`). It stays while the
    /// pointer is over it.
    pub fn panel(panel: impl Fn(&mut Window, &mut App) -> Option<PopupPanel> + 'static) -> Self {
        Self { panel: Some(std::rc::Rc::new(panel)), hide_delay: PANEL_HIDE_DELAY, ..Self::new("") }
    }

    /// A press on its owner ends it, as it does a component's own tooltip, and until the pointer comes again: for a panel that would be
    /// beside the menu that the press opens.
    pub fn ends_with_press(mut self) -> Self {
        self.ends_with_press = true;
        self
    }

    /// The shortcut after the title (`setShortcut`).
    pub fn shortcut(mut self, shortcut: Option<SharedString>) -> Self {
        self.shortcut = shortcut;
        self
    }

    /// Gray text after the title, in place of a shortcut (`IndentStatusBarUIContributor.createTooltip`).
    pub fn remark(mut self, remark: Option<SharedString>) -> Self {
        self.shortcut = remark;
        self.remark = true;
        self
    }

    /// Smaller text on a line under the title, such as a shortcut (`DiffUtil.createTooltipText`).
    pub fn appendix(mut self, appendix: Option<SharedString>) -> Self {
        self.appendix = appendix;
        self
    }

    /// Text under the title, its paragraphs split at `<p>` (`setDescription`).
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// A link below the description (`setLink`), running `action` when clicked; without one its
    /// action isn't ported.
    pub fn link(mut self, text: impl Into<SharedString>, action: Option<TooltipAction>) -> Self {
        self.link = Some(TooltipLink { text: text.into(), action });
        self
    }

    /// Where it shows relative to its owner (`setLocation`).
    pub fn location(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// How long the pointer rests on the owner before it shows (`setInitialDelay`).
    pub fn initial_delay(mut self, delay: Duration) -> Self {
        self.initial_delay = delay;
        self
    }

    /// It stays for as long as the pointer does (`setNeverHideOnTimeout`), as on a help button.
    pub fn never_hide_on_timeout(mut self) -> Self {
        self.never_hides = true;
        self
    }

    /// How long it stays once the pointer leaves the owner (`setHideDelay`).
    pub fn hide_delay(mut self, delay: Duration) -> Self {
        self.hide_delay = delay;
        self
    }

    /// Shows the tooltip for `element` (`installOn`), keeping its state under `id`, the element's
    /// own id.
    pub fn install_on<E>(self, element: E, id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> E
    where
        E: StatefulInteractiveElement + ParentElement,
    {
        let state = window.use_keyed_state(id.into(), cx, |_, cx| {
            let weak = cx.weak_entity();
            STATES.with(|states| {
                let mut states = states.borrow_mut();
                states.retain(|state| state.upgrade().is_some());
                states.push(weak);
            });
            // The window goes with its owner.
            cx.on_release(|state: &mut State, cx| state.close_window(cx)).detach();
            State::default()
        });
        let tooltip = std::rc::Rc::new(self);
        let element = element
            .on_hover({
                let (state, tooltip) = (state.clone(), tooltip.clone());
                move |hovered, window, cx| {
                    let mouse = window.mouse_position();
                    state.update(cx, |state, cx| match *hovered {
                        true if !state.has_text_at(&tooltip, mouse, cx) => {}
                        true if tooltip.known_after_entering => state.mouse_moved_in(mouse, cx),
                        true => state.mouse_entered(&tooltip, mouse, cx),
                        false => state.mouse_exited(&tooltip, cx),
                    })
                }
            })
            .on_mouse_move({
                let (state, tooltip) = (state.clone(), tooltip.clone());
                move |event, _, cx| {
                    // `mouseMoved` isn't called while a button is held.
                    if event.pressed_button.is_some() {
                        return state.update(cx, |state, cx| state.hide_popup(true, cx));
                    }
                    state.update(cx, |state, cx| match (state.has_text_at(&tooltip, event.position, cx), state.hovered) {
                        (true, true) => state.mouse_moved(event.position, cx),
                        (true, false) if tooltip.title_at.is_some() => state.mouse_moved_in(event.position, cx),
                        (true, false) => state.mouse_entered(&tooltip, event.position, cx),
                        // `IdeTooltipManager.hideCurrentNow`: over a part of its own.
                        (false, true) => {
                            state.hovered = false;
                            state.hide_popup(true, cx)
                        }
                        (false, false) => {}
                    })
                }
            })
            .capture_any_mouse_down({
                let (state, ends) = (state.clone(), tooltip.title_at.is_some() || tooltip.ends_with_press);
                move |event, _, cx| {
                    state.update(cx, |state, cx| {
                        state.pressed = true;
                        state.pressed_at = event.position;
                        // `IdeTooltipManager.eventDispatched`: a press ends a component's own tooltip, also one that hasn't shown yet.
                        if ends {
                            state.hide_popup(true, cx);
                        }
                    })
                }
            })
            // `ActionButton.actionPerformed` hides it (`HelpTooltip.hide`).
            .on_click({
                let state = state.clone();
                move |_, _, cx| state.update(cx, |state, cx| state.hide_popup(true, cx))
            })
            .child({
                let state = state.clone();
                let paint = {
                    let state = state.clone();
                    move |_, _, window: &mut Window, cx: &mut App| {
                        let shows = |state: &State| state.popup.is_some() || state.initial_show_scheduled;
                        if !shows(state.read(cx)) {
                            return;
                        }
                        // `IdeTooltipManager.eventDispatched`: so does a drag, wherever it has got to by then.
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase.capture() && event.pressed_button.is_some() && shows(state.read(cx)) {
                                state.update(cx, |state, cx| {
                                    state.hovered = state.owner.contains(&event.position);
                                    state.hide_popup(true, cx);
                                });
                            }
                        });
                    }
                };
                canvas(move |bounds, _, cx| state.update(cx, |state, _| state.owner = bounds), paint)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
            });
        // What the tooltip shows and where its owner is, for when it opens its window.
        let owner_window = window.window_handle();
        state.update(cx, |state, cx| {
            if state.tooltip.as_ref().is_some_and(|before| before.renewal != tooltip.renewal) {
                state.hide_popup(true, cx);
            }
            state.tooltip = Some(tooltip.clone());
            state.owner_window = Some(owner_window);
        });
        element
    }
}

/// `DefaultLinkButtonUI.focusInsets`: a link's text a pixel in from either side.
const LINK_FOCUS_INSET: f32 = 1.;

/// What a tooltip's link runs, with the place of the tooltip's owner in its window.
pub type TooltipAction = std::rc::Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;

type LinkAction = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct TooltipLink {
    text: SharedString,
    action: Option<TooltipAction>,
}

impl HelpTooltip {
    /// [`install_on`](Self::install_on) for an element built where the window and the app can't
    /// be changed: the tooltip installs itself when the element lays out.
    pub fn wrap<E>(self, element: E, id: impl Into<ElementId>) -> WithHelp<E>
    where
        E: StatefulInteractiveElement + ParentElement + IntoElement + 'static,
    {
        WithHelp { element, id: id.into(), help: self }
    }
}

/// An element with its help tooltip, from [`HelpTooltip::wrap`].
#[derive(gpui::IntoElement)]
pub struct WithHelp<E: StatefulInteractiveElement + ParentElement + IntoElement + 'static> {
    element: E,
    id: ElementId,
    help: HelpTooltip,
}

impl<E: StatefulInteractiveElement + ParentElement + IntoElement + 'static> gpui::RenderOnce for WithHelp<E> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.help.install_on(self.element, self.id, window, cx)
    }
}

/// Hides components' own tooltips before an action (`IdeTooltipManager`'s `AnActionListener`): one of the keymap, as the mouse's
/// presses hide them anyway.
pub(crate) fn hide_on_actions(cx: &mut App) {
    cx.observe_keystrokes(|event, _, cx| {
        if event.action.is_none() {
            return;
        }
        let live: Vec<_> = STATES.with(|states| states.borrow().iter().filter_map(|state| state.upgrade()).collect());
        for state in live {
            state.update(cx, |state, cx| {
                let is_own = state.tooltip.as_ref().is_some_and(|tooltip| tooltip.title_at.is_some());
                if is_own && (state.popup.is_some() || state.initial_show_scheduled) {
                    state.hide_popup(true, cx);
                }
            });
        }
    })
    .detach();
}

/// A shown tooltip: its owner's bounds and the pointer in them when it showed.
struct Popup {
    /// `myToolTipText`: a component's own text, which goes by the place of the pointer.
    text: Option<SharedString>,
    owner: Bounds<Pixels>,
    mouse: Point<Pixels>,
}

thread_local! {
    /// The tooltips' states, for `describe_shown`.
    static STATES: std::cell::RefCell<Vec<gpui::WeakEntity<State>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The help tooltips showing, for development tools: one line each, as
/// `TITLE\tSHORTCUT\tDESCRIPTION\tX,Y WxH` in the owner's window, its owner's bounds, and the
/// tooltip window's bounds on the screen.
pub fn describe_shown(cx: &mut App) -> Vec<String> {
    let live: Vec<_> = STATES.with(|states| states.borrow().iter().filter_map(|state| state.upgrade()).collect());
    let shown: Vec<_> = live.into_iter().filter(|state| state.read(cx).popup.is_some()).collect();
    shown
        .iter()
        .map(|state| {
            let (shown_as, window) = {
                let state = state.read(cx);
                (state.shown_as.clone(), state.window)
            };
            let bounds = window.and_then(|window| window.update(cx, |_, window, _| window.bounds()).ok());
            match bounds {
                Some(b) => format!(
                    "{shown_as}\twindow {},{} {}x{}",
                    f32::from(b.origin.x),
                    f32::from(b.origin.y),
                    f32::from(b.size.width),
                    f32::from(b.size.height)
                ),
                None => format!("{shown_as}\tno window"),
            }
        })
        .collect()
}

#[derive(Default)]
struct State {
    /// The last shown tooltip as `describe_shown` lists it.
    shown_as: String,
    /// How many times the tooltip has shown.
    shown: u64,
    /// What the tooltip shows, and its owner's window, as last rendered.
    tooltip: Option<std::rc::Rc<HelpTooltip>>,
    owner_window: Option<gpui::AnyWindowHandle>,
    /// The tooltip's window while it shows.
    window: Option<WindowHandle<TooltipWindow>>,
    /// Whether the pointer is over the tooltip (`isOverPopup`).
    over_popup: bool,
    owner: Bounds<Pixels>,
    popup: Option<Popup>,
    hovered: bool,
    /// Where the pointer was last.
    pointer: Point<Pixels>,
    initial_show_scheduled: bool,
    /// The owner was pressed since the pointer came, or since its popup opened: one showing now is its own (`setMasterPopup`).
    pressed: bool,
    /// Where that was. After a popup has closed, the press can be what tells that the pointer is there, before it comes.
    pressed_at: Point<Pixels>,
    /// The pending request of `popupAlarm`, a single scheduler: each request replaces the last.
    alarm: u64,
}

impl State {
    /// Whether a popup of the owner's window shows.
    fn owns_popup(&self) -> bool {
        self.owner_window.is_some_and(|owner| crate::popup_window::owns_popup(owner.window_id()))
    }

    /// Whether the tooltip is the one for a pointer at `mouse`.
    fn has_text_at(&self, tooltip: &HelpTooltip, mouse: Point<Pixels>, cx: &Context<Self>) -> bool {
        tooltip.at(mouse - self.owner.origin, cx).is_some() && !self.is_at_inner(cx)
    }

    /// Whether the pointer is over a part of the owner that has a tooltip of its own: the innermost component's shows, or the icon's in a
    /// field (`TextFieldWithPopupHandlerUI.getToolTipText`).
    fn is_at_inner(&self, cx: &Context<Self>) -> bool {
        let own = cx.entity_id();
        let is_inner = |state: &State| {
            state.hovered
                && state.owner_window == self.owner_window
                && self.owner != state.owner
                && self.owner.intersect(&state.owner) == state.owner
        };
        // The parts have heard of the mouse first.
        let others: Vec<_> = STATES.with(|states| states.borrow().iter().filter_map(|state| state.upgrade()).collect());
        others.iter().any(|state| state.entity_id() != own && is_inner(state.read(cx)))
    }

    /// The component's own text where the pointer is (`getToolTipText`).
    fn own_text(&self, cx: &App) -> Option<SharedString> {
        let title_at = self.tooltip.as_ref()?.title_at.as_ref()?;
        title_at(self.pointer - self.owner.origin, cx)
    }

    fn mouse_entered(&mut self, tooltip: &HelpTooltip, mouse: Point<Pixels>, cx: &mut Context<Self>) {
        self.hovered = true;
        self.pointer = mouse;
        self.pressed &= self.owns_popup() || self.pressed_at == mouse;
        // `mouseEntered`: a popup still showing (the pointer came back before it hid) is
        // cancelled, its window closed.
        self.popup = None;
        self.close_window(cx);
        self.initial_show_scheduled = true;
        self.schedule_show(mouse, tooltip.initial_delay, cx);
        cx.notify();
    }

    fn mouse_exited(&mut self, tooltip: &HelpTooltip, cx: &mut Context<Self>) {
        self.hovered = false;
        // `shouldForceHiding`: a tooltip with a link stays while the pointer is over it.
        self.schedule_hide(tooltip.link.is_none() && tooltip.panel.is_none(), tooltip.hide_delay, cx);
    }

    /// `mouseMoved`: once the first show has run, a move asks again; a tooltip already showing
    /// stays, but the request replaces its dismissal.
    fn mouse_moved(&mut self, mouse: Point<Pixels>, cx: &mut Context<Self>) {
        self.pointer = mouse;
        if self.hovered && !self.initial_show_scheduled {
            self.schedule_show(mouse, RESHOW_DELAY, cx);
        }
    }

    /// `HelpTooltipManager.showTooltip` for a move that is the first to have a text.
    fn mouse_moved_in(&mut self, mouse: Point<Pixels>, cx: &mut Context<Self>) {
        self.hovered = true;
        self.mouse_moved(mouse, cx);
    }

    fn schedule_show(&mut self, mouse: Point<Pixels>, delay: Duration, cx: &mut Context<Self>) {
        self.alarm += 1;
        let alarm = self.alarm;
        cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let _ = this.update(cx, |state, cx| {
                if state.alarm != alarm {
                    return;
                }
                state.initial_show_scheduled = false;
                // It may have come there under the pointer, as a button that shows while the mouse is over its row.
                if state.is_at_inner(cx) {
                    return;
                }
                // One that shows stays, unless the pointer is at another text by now.
                let text = state.own_text(cx);
                let stays = state.popup.as_ref().is_some_and(|popup| text.is_none() || text == popup.text);
                // A drag in progress keeps the pointer's events with the dragged component.
                let ends = state.tooltip.as_ref().is_some_and(|tooltip| tooltip.ends_with_press);
                if stays || cx.has_active_drag() || (state.pressed && (ends || state.owns_popup())) {
                    return;
                }
                state.close_window(cx);
                // `HelpTooltip`'s popup shows at once (`AbstractPopup` has no fade).
                state.popup = Some(Popup { text, owner: state.owner, mouse: mouse - state.owner.origin });
                state.shown += 1;
                state.open_window(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn schedule_hide(&mut self, force: bool, delay: Duration, cx: &mut Context<Self>) {
        self.alarm += 1;
        let alarm = self.alarm;
        cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let _ = this.update(cx, |state, cx| {
                if state.alarm == alarm {
                    state.hide_popup(force, cx);
                }
            });
        })
        .detach();
    }

    /// `hidePopup`: unless forced, a tooltip the pointer is over stays.
    fn hide_popup(&mut self, force: bool, cx: &mut Context<Self>) {
        self.initial_show_scheduled = false;
        self.alarm += 1;
        if self.over_popup && !force {
            return;
        }
        self.over_popup = false;
        if self.popup.take().is_some() {
            cx.notify();
        }
        self.close_window(cx);
    }

    /// Opens the tooltip's window (`JBPopup` shown heavyweight) beside its owner, in its owner's
    /// window's place on the screen.
    fn open_window(&mut self, cx: &mut Context<Self>) {
        let (Some(popup), Some(tooltip), Some(owner_window)) = (self.popup.as_ref(), self.tooltip.clone(), self.owner_window) else {
            return;
        };
        let (owner, mouse, showing) = (popup.owner, popup.mouse, self.shown);
        let Some(tooltip) = tooltip.at(self.pointer - owner.origin, cx).map(|tooltip| std::rc::Rc::new(tooltip.into_owned())) else {
            return;
        };
        let state = cx.weak_entity();
        cx.defer(move |cx| {
            let opened = cx.update_window(owner_window, |_, window, cx| {
                // `masterPopupOpenCondition`: not while a Got It tooltip points at its owner.
                if tooltip.title_at.is_none() && crate::got_it_tooltip::points_at(owner, window, cx) {
                    return None;
                }
                let panel = match &tooltip.panel {
                    Some(panel) => Some(panel(window, cx)?),
                    None => None,
                };
                let layout = TipLayout::of(&tooltip, window, cx);
                let size = panel.as_ref().map_or_else(|| layout.size(), |panel| panel.size);
                let offset = tooltip.alignment.point_for(owner.size, size, mouse, cx);
                // In screen points: the owner's window's origin and the point in it.
                let window_origin = window.bounds().origin;
                let mut rect = Bounds::new(window_origin + owner.origin + offset, size);
                // `AbstractPopup.show` fits the window on the screen (`ScreenUtil.moveToFit`), and a
                // cursor tooltip that would cover the pointer goes above it.
                if let Some(allowed) = crate::popup_window::allowed_bounds(window, cx) {
                    move_to_fit(&mut rect, allowed);
                }
                let pointer = window_origin + owner.origin + mouse;
                if tooltip.alignment == Alignment::Cursor && panel.is_none() && rect.contains(&pointer) {
                    rect.origin.y = pointer.y - size.height - px(5.);
                }
                let local = rect.origin - window_origin;
                let shown_as = format!(
                    "{}\t{}\t{}\t{},{} {}x{}\towner {:?}",
                    tooltip.title,
                    tooltip.shortcut.as_deref().unwrap_or(""),
                    tooltip.description.as_deref().unwrap_or(""),
                    f32::from(local.x),
                    f32::from(local.y),
                    f32::from(size.width),
                    f32::from(size.height),
                    owner
                );
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(rect)),
                    titlebar: None,
                    focus: false,
                    kind: crate::popup_window::kind(window),
                    is_movable: false,
                    is_resizable: false,
                    is_minimizable: false,
                    window_background: WindowBackgroundAppearance::Transparent,
                    display_id: window.display(cx).map(|display| display.id()),
                    ..Default::default()
                };
                let dismissal = if layout.multiline { MULTILINE_DISMISS_DELAY } else { DISMISS_DELAY };
                let dismissal = (panel.is_none() && !tooltip.never_hides).then_some(dismissal);
                Some((shown_as, options, panel, dismissal))
            });
            let Ok(Some((shown_as, options, panel, dismissal))) = opened else { return };
            if let Some(state) = state.upgrade() {
                state.update(cx, |state, cx| {
                    state.shown_as = shown_as;
                    if let Some(delay) = dismissal {
                        state.schedule_hide(true, delay, cx);
                    }
                });
            }
            let view_state = state.clone();
            let task = cx.open_window(options, move |window, cx| {
                // `initPopupBuilder`: a heavyweight popup with the system's shadow and rim, and no
                // border of its own (no theme sets `ToolTip.paintBorder`).
                let layout = TipLayout::of(&tooltip, window, cx);
                let corner = if panel.is_some() { crate::popup_window::PopupCornerType::RoundedWindow } else { layout.corner() };
                let click_through = tooltip.link.is_none() && panel.is_none();
                let border = panel.is_some().then(|| crate::popup_window::default_border(cx));
                crate::popup_window::configure_mouse(window, corner, border, click_through, cx);
                cx.new(|_| TooltipWindow { tooltip, panel, state: view_state })
            });
            cx.spawn(async move |cx| {
                let Ok(handle) = task.await else { return };
                cx.update(|cx| {
                    // The tooltip may have hidden, or shown again, while the window opened.
                    let current = state.upgrade().filter(|state| {
                        let state = state.read(cx);
                        state.popup.is_some() && state.shown == showing
                    });
                    match current {
                        // A window this one replaces closes: none is left without its state.
                        Some(state) => state.update(cx, |state, cx| {
                            if let Some(old) = state.window.replace(handle) {
                                cx.defer(move |cx| _ = old.update(cx, |_, window, _| window.remove_window()));
                            }
                        }),
                        None => _ = handle.update(cx, |_, window, _| window.remove_window()),
                    }
                });
            })
            .detach();
        });
    }

    fn close_window(&mut self, cx: &mut App) {
        if let Some(window) = self.window.take() {
            cx.defer(move |cx| _ = window.update(cx, |_, window, _| window.remove_window()));
        }
    }
}

/// A tooltip's window: its panel, as large as the window.
struct TooltipWindow {
    tooltip: std::rc::Rc<HelpTooltip>,
    panel: Option<PopupPanel>,
    state: gpui::WeakEntity<State>,
}

impl gpui::Render for TooltipWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tooltip = &self.tooltip;
        let layout = TipLayout::of(tooltip, window, cx);
        // The link's action hides the tooltip first (`MyActionLink.hidePopup`).
        let on_link = tooltip.link.as_ref().map(|link| {
            let (action, state) = (link.action.clone(), self.state.clone());
            std::rc::Rc::new(move |_: &mut Window, cx: &mut App| {
                let owner = state.update(cx, |state, cx| {
                    state.hide_popup(true, cx);
                    Some((state.owner_window?, state.owner))
                });
                if let (Some(action), Ok(Some((owner_window, owner)))) = (action.clone(), owner) {
                    // The tooltip's own window is handling the click.
                    cx.defer(move |cx| _ = owner_window.update(cx, |_, window, cx| action(owner, window, cx)));
                }
            }) as LinkAction
        });
        let unported_link = tooltip.link.as_ref().is_some_and(|link| link.action.is_none());
        let (is_panel, hide_delay) = (self.panel.is_some(), tooltip.hide_delay);
        let panel = match &self.panel {
            Some(panel) => (panel.render)(window, cx),
            None => layout.render_with_link(on_link, unported_link, cx).into_any_element(),
        };
        // `OverTipMouseListener`: the pointer over the tooltip keeps it; leaving it hides it.
        let state = self.state.clone();
        div()
            .id("help-tooltip")
            .size_full()
            .relative()
            .on_hover(move |over, _, cx| {
                state
                    .update(cx, |state, cx| {
                        state.over_popup = *over;
                        if !*over && is_panel {
                            state.schedule_hide(true, hide_delay, cx);
                        } else if !*over {
                            state.hide_popup(false, cx);
                        }
                    })
                    .ok();
            })
            .child(panel)
    }
}

/// `ScreenUtil.moveToFit`: `rect` moved inside `container`, its right and bottom edges first.
pub fn move_to_fit(rect: &mut Bounds<Pixels>, container: Bounds<Pixels>) {
    if rect.right() > container.right() {
        rect.origin.x = container.right() - rect.size.width;
    }
    if rect.left() < container.left() {
        rect.origin.x = container.left();
    }
    if rect.bottom() > container.bottom() {
        rect.origin.y = container.bottom() - rect.size.height;
    }
    if rect.top() < container.top() {
        rect.origin.y = container.top();
    }
}

/// `ScreenUtil.fitToScreen`: `rect` moved inside `screen`, and cut to it where it is larger.
pub fn fit_to_screen(rect: &mut Bounds<Pixels>, screen: Bounds<Pixels>) {
    move_to_fit(rect, screen);
    rect.size = rect.size.min(&screen.size);
}

/// A tooltip's rows as `createTipPanel` lays them out: the title with its shortcut (`Header`),
/// then the description's paragraphs (`Paragraph`), in a `VerticalLayout` with
/// `HelpTooltip.verticalGap` between them, inside the text border.
struct TipLayout {
    /// The title, if it has more in it than lines of text.
    rich: Option<PlacedLabel>,
    rows: Vec<TipRow>,
    /// `isMultiline`: the text border and the corners are a multiline tooltip's.
    multiline: bool,
    insets: Insets,
    width: Pixels,
    height: i32,
    /// The shortcut's color, if it isn't a shortcut's.
    shortcut_color: Option<gpui::Hsla>,
}

/// A line of the tooltip: the title's or a paragraph's, its shortcut at the end of the title's
/// last line.
struct TipRow {
    /// What the title begins with in italics (`<i>`), a run of its own.
    slanted: Option<SharedString>,
    text: SharedString,
    shortcut: Option<SharedString>,
    font_size: Pixels,
    color: gpui::Hsla,
    metrics: crate::FontMetrics,
    /// The space above it: `HelpTooltip.verticalGap` before a component, none between the lines
    /// of one.
    gap_before: i32,
    /// Whether it is the link.
    link: bool,
}

/// `DiffUtil.createTooltipText`'s second line: its `margin-top:5px`, as Swing's labels take it.
const APPENDIX_MARGIN: i32 = 6;

/// Its `font-size:small`: to the label's font as Swing's small size is to its medium one, in whole points. Checked with the usual
/// 13 points only.
fn appendix_size(font_size: Pixels) -> Pixels {
    (font_size * (12. / 14.)).floor()
}

/// The lines of a label's HTML: `<br>` and list items (`<ul>`, `<li>`, unstyled and unindented as
/// the tooltips' lists ask) break them; other tags are dropped and entities decoded.
fn html_lines(html: &str) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        lines.last_mut().unwrap().push_str(&rest[..open]);
        let Some(close) = rest[open..].find('>') else { break };
        let tag = rest[open + 1..open + close].trim().to_ascii_lowercase();
        let name = tag.trim_start_matches('/').split([' ', '/']).next().unwrap_or("");
        let breaks = matches!(name, "br" | "ul" | "li") && !(name == "li" && tag.starts_with('/'));
        if breaks && !lines.last().unwrap().trim().is_empty() {
            lines.push(String::new());
        }
        rest = &rest[open + close + 1..];
    }
    lines.last_mut().unwrap().push_str(rest);
    lines.into_iter().map(|line| crate::html::decoded(&line).trim().to_owned()).filter(|line| !line.is_empty()).collect()
}

impl TipLayout {
    fn new(
        title: &SharedString,
        not_html: bool,
        shortcut: Option<&SharedString>,
        appendix: Option<&SharedString>,
        description: Option<&SharedString>,
        link: Option<&SharedString>,
        window: &Window,
        cx: &App,
    ) -> Self {
        let t = cx.theme();
        let base = t.ui_font_size;
        let foreground = t.color_chain(&["ToolTip.foreground", "Label.foreground"], 0xDFE1E5);
        // `deriveHeaderFont` and `deriveDescriptionFont`: without a title, the description has the title's font.
        let header_size = base + px(t.int("HelpTooltip.fontSizeDelta", 0) as f32);
        let description_delta = if title.is_empty() { "HelpTooltip.fontSizeDelta" } else { "HelpTooltip.descriptionSizeDelta" };
        let description_size = base + px(t.int(description_delta, 0) as f32);
        // `INFO_COLOR`: `ToolTip.infoForeground`, else `ContextHelp.FOREGROUND`.
        let info = t.color_chain(&["ToolTip.infoForeground", "Label.infoForeground"], if t.is_dark() { 0x8C8C8C } else { 0x787878 });
        let font = crate::fonts::ui_font(&t.ui_font_family);
        let gap = std::cell::Cell::new(APPENDIX_MARGIN);
        // `HelpTooltip.maxWidth`: a label wider than this wraps in a `<div>` this wide.
        let max_width = px(t.int("HelpTooltip.maxWidth", 250) as f32);
        // `XmlStringUtil.stripHtml`.
        let title = if not_html { title.to_string() } else { title.trim_start_matches("<html>").trim_end_matches("</html>").to_owned() };
        // HTML shows a line's end as a space, one with those around it.
        let title = if !not_html && title.contains('\n') {
            title.split([' ', '\n']).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
        } else {
            title
        };
        let title = title.as_str();
        let slanted =
            title.strip_prefix("<i>").filter(|_| !not_html).and_then(|title| title.split_once("</i>")).map(|(slanted, _)| slanted);
        // A title with paragraphs or a list in it.
        let label = Some(title).filter(|title| !not_html && HtmlLabel::needed_for(title));
        let label = label.map(|title| HtmlLabel::new(title, header_size, foreground, cx));
        let (mut rich, mut wraps) = (None::<PlacedLabel>, false);
        let mut rows = Vec::new();
        let mut width = px(0.);
        let mut multiline = false;
        // A component (`Header` or `Paragraph`): its lines, each as wide as Swing measures it
        // (`BoundWidthLabel`).
        let mut component = |lines: Vec<String>, shortcut: Option<&SharedString>, font_size: Pixels, color| {
            // The labels are HTML: each run of text is a view, whose width is rounded
            // (`FontMetrics.charsWidth`), and the shortcut is a run of its own (`getShortcutAsHtml`).
            let run = |text: &str| crate::text_metrics::java_text_width(text, &font, font_size, window).round();
            let slanted_font = gpui::Font { style: gpui::FontStyle::Italic, ..font.clone() };
            let slanted_run = |text: &str| crate::text_metrics::java_text_width(text, &slanted_font, font_size, window).round();
            let slanted = slanted.filter(|_| rows.is_empty());
            let measure = |text: &str| {
                let (start, text) = match slanted.and_then(|slanted| Some((slanted, text.strip_prefix(slanted)?))) {
                    Some((slanted, text)) => (slanted_run(slanted), text),
                    None => (0., text),
                };
                let key = shortcut.map_or("", |shortcut| shortcut.as_ref());
                px(start + text.strip_suffix(key).map_or_else(|| run(text), |title| run(title) + run(key)))
            };
            let mut wrapped = Vec::new();
            let wide = lines.iter().any(|line| wrapped_text::is_wide(line));
            let mut lines = lines.into_iter().peekable();
            while let Some(line) = lines.next() {
                let before_empty = lines.peek().is_some_and(|next| next.is_empty());
                let end_width = if before_empty { wrapped_text::break_width(&font, font_size, window) } else { 0. };
                if measure(&line) > max_width {
                    multiline = true;
                    let start = slanted.filter(|slanted| line.starts_with(*slanted)).unwrap_or("");
                    let end = shortcut.filter(|shortcut| line.ends_with(shortcut.as_ref())).map_or("", |shortcut| shortcut.as_ref());
                    let middle = &line[start.len()..line.len() - end.len()];
                    let least = wrapped_text::least_width([(start, &slanted_font), (middle, &font), (end, &font)], font_size, window);
                    let room = max_width.max(px(least + end_width));
                    width = width.max(room);
                    // HTML shows spaces in a row as one.
                    let mut middle = middle.to_owned();
                    while middle.contains("  ") {
                        middle = middle.replace("  ", " ");
                    }
                    let runs =
                        [(start, &slanted_font), (middle.as_str(), &font), (end, &font)].into_iter().filter(|(text, _)| !text.is_empty());
                    let runs: Vec<Run> = runs.map(|(text, font)| Run { wide, ..Run::new(text.to_owned(), font.clone(), color) }).collect();
                    let laid_out = wrapped_text::layout(&runs, room.into(), font_size, false, window, cx);
                    wrapped.extend(laid_out.iter().map(|line| {
                        let text: String = line.pieces.iter().map(|piece| piece.text.as_ref()).collect();
                        text.trim_end_matches(' ').to_owned()
                    }));
                } else {
                    width = width.max(measure(&line) + px(end_width));
                    wrapped.push(line);
                }
            }
            // `hasSeveralRows`.
            multiline |= wrapped.len() > 1;
            let metrics = crate::FontMetrics::new(&t.ui_font_family, font_size, gpui::FontWeight::NORMAL, cx);
            let count = wrapped.len();
            for (index, line) in wrapped.into_iter().enumerate() {
                // The title's HTML ends with two non-breaking spaces and the shortcut
                // (`getShortcutAsHtml`), which then paints in its own colour.
                let shortcut = shortcut.filter(|_| index + 1 == count);
                let text = match shortcut {
                    Some(shortcut) => line.strip_suffix(&format!("\u{a0}\u{a0}{shortcut}")).unwrap_or(&line).to_owned(),
                    None => line,
                };
                let gap_before = if index == 0 && (!rows.is_empty() || label.is_some()) { gap.get() } else { 0 };
                let slanted = slanted.filter(|slanted| index == 0 && text.starts_with(*slanted));
                let text = text[slanted.map_or(0, str::len)..].to_owned();
                let slanted = slanted.map(|slanted| slanted.to_owned().into());
                rows.push(TipRow {
                    slanted,
                    text: text.into(),
                    shortcut: shortcut.cloned(),
                    font_size,
                    color,
                    metrics,
                    gap_before,
                    link: false,
                });
            }
        };
        if let Some(label) = &label {
            let natural = label.natural_width(window, cx).ceil();
            let room = f32::from(max_width).max(label.least_width(window, cx));
            let placed = label.place(natural.min(room), window, cx);
            wraps = natural > f32::from(max_width) || placed.lines > 1;
            rich = Some(placed);
        } else if !title.is_empty() {
            let title =
                title.strip_prefix("<i>").and_then(|title| title.split_once("</i>")).map_or(title.to_string(), |(a, b)| format!("{a}{b}"));
            let text = match shortcut {
                Some(shortcut) => format!("{title}\u{a0}\u{a0}{shortcut}"),
                None => title,
            };
            let lines = match not_html {
                true => vec![text.trim().to_owned()],
                false => text.replace("<br/>", "<br>").split("<br>").map(|line| crate::html::decoded(line).trim().to_owned()).collect(),
            };
            component(lines, shortcut, header_size, foreground);
        }
        if let Some(appendix) = appendix {
            component(vec![appendix.to_string()], None, appendix_size(header_size), foreground);
        }
        gap.set(t.int("HelpTooltip.verticalGap", 4));
        // `PARAGRAPH_SPLITTER`.
        let split = |text: &'static str| move |part: &str| part.split(text).map(str::to_owned).collect::<Vec<_>>();
        let paragraphs = description.map(|text| split("<p>")(text).iter().flat_map(|part| split("<p/>")(part)).collect::<Vec<_>>());
        let paragraphs: Vec<String> = paragraphs.unwrap_or_default().into_iter().filter(|part| !part.is_empty()).collect();
        let several = paragraphs.len() > 1;
        for paragraph in paragraphs {
            component(html_lines(&paragraph), None, description_size, if title.is_empty() { foreground } else { info });
        }
        // The link (`MyActionLink`): the description's font, `ToolTip.linkForeground`.
        if let Some(link) = link {
            let color = t.color_chain(&["ToolTip.linkForeground", "Link.activeForeground", "link.foreground"], 0x589DF6);
            let size = description_size;
            component(vec![link.to_string()], None, size, color);
            if let Some(row) = rows.last_mut() {
                row.link = true;
            }
            // `DefaultLinkButtonUI.focusInsets`: a pixel either side of the text.
            let link_font = crate::fonts::ui_font(&t.ui_font_family);
            width = width.max(crate::text_metrics::java_string_width(link, &link_font, size, window) + px(2. * LINK_FOCUS_INSET));
        }
        // `textBorder`: a title with a description, or a description with a link, is multiline.
        multiline |=
            wraps || several || appendix.is_some() || description.is_some_and(|d| !d.is_empty()) && (!title.is_empty() || link.is_some());
        let insets = if multiline {
            t.defaults().insets("HelpTooltip.defaultTextBorderInsets").unwrap_or(Insets::new(12, 16, 16, 16))
        } else {
            t.defaults().insets("HelpTooltip.smallTextBorderInsets").unwrap_or(Insets::new(8, 12, 9, 12))
        };
        let height = rows.iter().map(|row| row.metrics.height + row.gap_before).sum::<i32>();
        let (rich_width, rich_height) = rich.as_ref().map_or((0., 0), |label| (label.size.width, label.size.height as i32));
        Self { rich, rows, multiline, insets, width: width.max(px(rich_width)), height: height + rich_height, shortcut_color: None }
    }

    fn size(&self) -> gpui::Size<Pixels> {
        size(
            self.width + px((self.insets.left + self.insets.right) as f32),
            px((self.height + self.insets.top + self.insets.bottom) as f32),
        )
    }

    fn of(tooltip: &HelpTooltip, window: &Window, cx: &App) -> Self {
        let link = tooltip.link.as_ref().map(|link| &link.text);
        let (shortcut, appendix) = (tooltip.shortcut.as_ref(), tooltip.appendix.as_ref());
        let layout = Self::new(&tooltip.title, tooltip.not_html, shortcut, appendix, tooltip.description.as_ref(), link, window, cx);
        Self { shortcut_color: tooltip.remark.then(crate::color_util::gray), ..layout }
    }

    fn corner(&self) -> PopupCornerType {
        if self.multiline { PopupCornerType::RoundedMultilineTooltip } else { PopupCornerType::RoundedTooltip }
    }

    /// The rows in a column, each a Swing label.
    fn rows_element(self, on_link: Option<LinkAction>, unported_link: bool, cx: &App) -> gpui::Div {
        let t = cx.theme();
        let shortcut_color = self.shortcut_color.unwrap_or_else(|| shortcut_foreground(t));
        let width = self.width;
        div().font(crate::fonts::ui_font(&t.ui_font_family)).whitespace_nowrap().flex().flex_col().children(self.rows.into_iter().map(
            move |row| {
                let text: gpui::AnyElement = match row.shortcut {
                    Some(shortcut) => div()
                        .flex()
                        .child(format!("{}\u{a0}\u{a0}", row.text))
                        .child(div().text_color(shortcut_color).child(shortcut))
                        .into_any_element(),
                    None => match row.slanted {
                        Some(slanted) => div().flex().child(div().italic().child(slanted)).child(row.text).into_any_element(),
                        None => row.text.into_any_element(),
                    },
                };
                let line = div()
                    .relative()
                    .mt(px(row.gap_before as f32))
                    .w(width)
                    .h(px(row.metrics.height as f32))
                    .text_size(row.font_size)
                    .text_color(row.color)
                    .child(
                        div()
                            .absolute()
                            .left(px(if row.link { LINK_FOCUS_INSET } else { 0. }))
                            .top(row.metrics.top_for_baseline(row.metrics.ascent))
                            .line_height(row.metrics.line_height())
                            .child(text),
                    );
                // The link: clicked, it runs its action; one that does nothing is marked.
                match (&on_link, row.link) {
                    (Some(on_link), true) => {
                        let on_link = on_link.clone();
                        let link = line
                            .id("help-tooltip-link")
                            .cursor_pointer()
                            .on_click(move |_, window, cx| on_link(window, cx))
                            .into_any_element();
                        crate::unported::wrap(link, unported_link)
                    }
                    _ => line.into_any_element(),
                }
            },
        ))
    }

    /// The panel, its link running `on_link` when clicked, marked unported when it does nothing.
    fn render_with_link(mut self, on_link: Option<LinkAction>, unported_link: bool, cx: &mut App) -> gpui::Div {
        let rich = self.rich.take().map(|label| label.render(cx));
        let t = cx.theme();
        let bg = t.color_chain(&["ToolTip.background", "Popup.background"], 0x26282C);
        let insets = self.insets;
        // The window is the panel's preferred size, whatever room its owner has (gpui's
        // `anchored` is a flex row that would shrink it). Where the UI is scaled, the window is a little larger, as the
        // system makes it whole units large.
        let window_size = self.size();
        div()
            .bg(bg)
            .flex_none()
            .size_full()
            .min_w(window_size.width)
            .min_h(window_size.height)
            .pt(px(insets.top as f32))
            .pb(px(insets.bottom as f32))
            .pl(px(insets.left as f32))
            .pr(px(insets.right as f32))
            .children(rich)
            .child(self.rows_element(on_link, unported_link, cx))
    }
}

/// A help tooltip with a title alone (`HelpTooltip.setTitle`, `createTipPanel`), for a popup its
/// owner places.
pub struct TipPanel(pub SharedString);

impl TipPanel {
    pub fn size(&self, window: &Window, cx: &App) -> gpui::Size<Pixels> {
        TipLayout::new(&self.0, false, None, None, None, None, window, cx).size()
    }
}

impl gpui::Render for TipPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        TipLayout::new(&self.0, false, None, None, None, None, window, cx).render_with_link(None, false, cx)
    }
}

/// `JBUI.CurrentTheme.Tooltip.shortcutForeground`
pub(crate) fn shortcut_foreground(theme: &crate::Theme) -> gpui::Hsla {
    theme.color_or("ToolTip.shortcutForeground", if theme.is_dark() { 0x999999 } else { 0x787878 })
}

/// A component with a tooltip text of its own (`setToolTipText`), shown over all of it.
pub fn tipped(id: impl Into<ElementId>, text: impl Into<SharedString>, component: impl IntoElement) -> WithHelp<gpui::Stateful<gpui::Div>> {
    let id = id.into();
    let owner = div().id(id.clone()).relative().child(component);
    HelpTooltip::new(text).of_component().wrap(owner, id)
}

/// The help tooltip shared by toolbar buttons and status widgets: a title shown below the pointer.
pub fn with_help<E: StatefulInteractiveElement + ParentElement>(
    element: E,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> E {
    HelpTooltip::new(text).install_on(element, id, window, cx)
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    struct Owner(HelpTooltip);

    impl gpui::Render for Owner {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.clone().install_on(div().id("owner").size_full(), "help", window, cx)
        }
    }

    /// For how many seconds a tooltip shows while the pointer rests on its owner, up to 40.
    fn shown_for(tooltip: HelpTooltip, cx: &mut TestAppContext) -> usize {
        let (_, mut cx) = cx.add_window_view(|_, _| Owner(tooltip));
        cx.run_until_parked_with_frame();
        cx.simulate_mouse_move(point(px(20.), px(20.)), None, gpui::Modifiers::default());
        cx.advance_clock(INITIAL_RESHOW_DELAY);
        let mut seconds = 0;
        while seconds < 40 && cx.windows().len() > 1 {
            cx.advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            seconds += 1;
        }
        cx.update(|window, _| window.remove_window());
        seconds
    }

    #[gpui::test]
    fn longer_tooltips_stay_longer(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        assert_eq!(shown_for(HelpTooltip::new("Build"), cx), 10);
        assert_eq!(shown_for(HelpTooltip::new("Build").description("Makes it."), cx), 30);
        assert_eq!(shown_for(HelpTooltip::new("").description("Makes it."), cx), 10);
        assert_eq!(shown_for(HelpTooltip::new("").description("Makes it.").never_hide_on_timeout(), cx), 40);
    }

    struct Fields(Vec<gpui::Entity<crate::text_field::TextField>>);

    impl gpui::Render for Fields {
        /// Fields with an icon at the right, 40 apart: with the tooltip on both, on the icon, with a silent icon, disabled with both,
        /// and one with a button.
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            use crate::field_extensions::Extension;
            let rows = self.0.iter().enumerate().map(|(row, field)| {
                let icon = Extension::action("expui/general/add.svg", HelpTooltip::new("Icon"), |_, _| {});
                let icon = match row {
                    2 => Extension { tooltip: None, ..icon },
                    4 => Extension { focusable: true, ..icon },
                    _ => icon,
                };
                let own = (row != 1).then(|| HelpTooltip::new("Own"));
                let field = crate::form::BorderedField::new(field.clone(), 200.).with_extension(icon).enabled(row != 3).tooltip(own);
                div().absolute().top(px(row as f32 * 40.)).child(field)
            });
            div().size_full().children(rows)
        }
    }

    /// As `ExtendableTextField` shows them.
    #[gpui::test]
    fn an_icon_in_a_field_has_its_own(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (_, mut cx) = cx.add_window_view(|_, cx| Fields((0..5).map(|_| cx.new(crate::text_field::TextField::new)).collect()));
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let mut at = |x: f32, row: usize| {
            cx.simulate_mouse_move(point(px(x), px(row as f32 * 40. + 17.)), None, gpui::Modifiers::default());
            cx.run_until_parked();
            cx.advance_clock(Duration::from_millis(1300));
            cx.run_until_parked();
            let shown = cx.update(|_, cx| describe_shown(cx));
            shown.iter().map(|shown| shown.split('\t').next().unwrap_or_default().to_owned()).collect::<Vec<_>>().join(" and ")
        };
        let seen: Vec<_> = (0..5).map(|row| [at(16., row), at(186., row), at(100., row)].join(", ")).collect();
        assert_eq!(seen, ["Own, Icon, Own", ", Icon, ", "Own, Own, Own", "Own, Own, Own", "Own, Icon, Own"]);
    }

    /// A row with a card, and a button that is there while the mouse is over the row.
    #[derive(Default)]
    struct RowWithButton {
        is_hovered: bool,
    }

    impl gpui::Render for RowWithButton {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let button = self.is_hovered.then(|| {
                let button = div().id("button").absolute().right_0().size(px(20.));
                HelpTooltip::new("Close").install_on(button, "button-help", window, cx)
            });
            let row = div().id("row").relative().w(px(200.)).h(px(20.)).children(button);
            let row = HelpTooltip::new("Card").install_on(row, "row-help", window, cx);
            div().id("hover").w(px(200.)).child(row).on_hover(cx.listener(|this, hovered, _, cx| {
                this.is_hovered = *hovered;
                cx.notify();
            }))
        }
    }

    #[gpui::test]
    fn a_button_that_comes_under_the_mouse_has_its_own(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (_, mut cx) = cx.add_window_view(|_, _| RowWithButton::default());
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        for (x, text) in [(190., "Close"), (20., "Card"), (190., "Close")] {
            cx.simulate_mouse_move(point(px(x), px(10.)), None, gpui::Modifiers::default());
            cx.run_until_parked_with_frame();
            cx.advance_clock(Duration::from_millis(1300));
            cx.run_until_parked_with_frame();
            let shown = cx.update(|_, cx| describe_shown(cx));
            let shown: Vec<_> = shown.iter().map(|shown| shown.split('\t').next().unwrap_or_default()).collect();
            assert_eq!(shown, [text]);
        }
    }

    #[gpui::test]
    fn a_press_ends_one_that_asks_for_it(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        // The one that stays comes last, as the pointer can't leave its owner.
        for ends in [true, false] {
            let tooltip = HelpTooltip::new("Card");
            let tooltip = if ends { tooltip.ends_with_press() } else { tooltip };
            let (_, mut cx) = cx.add_window_view(|_, _| Owner(tooltip));
            let cx = &mut cx;
            cx.run_until_parked_with_frame();
            cx.simulate_mouse_move(point(px(5.), px(5.)), None, gpui::Modifiers::default());
            cx.run_until_parked();
            cx.advance_clock(Duration::from_millis(1300));
            cx.run_until_parked();
            assert_eq!(cx.update(|_, cx| describe_shown(cx)).len(), 1);
            cx.simulate_mouse_down(point(px(5.), px(5.)), gpui::MouseButton::Right, gpui::Modifiers::default());
            cx.run_until_parked();
            assert_eq!(cx.update(|_, cx| describe_shown(cx)).len(), usize::from(!ends));
            // The pointer still rests there, and moves a little.
            cx.simulate_mouse_up(point(px(5.), px(5.)), gpui::MouseButton::Right, gpui::Modifiers::default());
            cx.simulate_mouse_move(point(px(6.), px(5.)), None, gpui::Modifiers::default());
            cx.advance_clock(Duration::from_millis(1300));
            cx.run_until_parked();
            assert_eq!(cx.update(|_, cx| describe_shown(cx)).len(), usize::from(!ends));
        }
    }

    #[gpui::test]
    fn another_parts_text_replaces_the_shown_one(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let by_place = HelpTooltip::by_place(|at, _| match f32::from(at.x) {
            ..20. => Some("One".into()),
            ..40. => Some("Two".into()),
            _ => None,
        });
        let (_, mut cx) = cx.add_window_view(|_, _| Owner(by_place));
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let shown = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            let shown = cx.update(|_, cx| describe_shown(cx));
            shown.first().map(|shown| shown.split('\t').next().unwrap().to_owned())
        };
        let move_to = |x: f32, cx: &mut gpui::VisualTestContext| {
            cx.simulate_mouse_move(point(px(x), px(5.)), None, gpui::Modifiers::default());
            cx.run_until_parked();
        };
        move_to(5., cx);
        cx.advance_clock(Duration::from_millis(1300));
        assert_eq!(shown(cx).as_deref(), Some("One"));
        move_to(25., cx);
        assert_eq!(shown(cx).as_deref(), Some("One"));
        cx.advance_clock(RESHOW_DELAY);
        assert_eq!(shown(cx).as_deref(), Some("Two"));
        move_to(45., cx);
        assert_eq!(shown(cx), None);
        // Typing leaves it, and an action hides it.
        cx.update(|_, cx| {
            cx.bind_keys([gpui::KeyBinding::new("cmd-k", crate::PerformAction { id: "Some".into() }, None)]);
            cx.on_action(|_: &crate::PerformAction, _| {});
        });
        move_to(5., cx);
        cx.advance_clock(Duration::from_millis(1300));
        cx.simulate_keystrokes("a");
        assert_eq!(shown(cx).as_deref(), Some("One"));
        cx.simulate_keystrokes("cmd-k");
        assert_eq!(shown(cx), None);
    }

    #[gpui::test]
    fn a_title_with_a_list(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let title =
                "<html>See <code>git reset</code>:<ul><li><b>Mixed</b> resets</li><li><b>Hard</b> as <em>well</em></li></ul></html>";
            let layout = TipLayout::new(&title.into(), false, None, None, None, None, window, cx);
            let label = layout.rich.expect("a label");
            assert_eq!((label.lines, layout.rows.len()), (3, 0));
            assert!(layout.multiline);
            // The lines, and the list's margins above and under it, in whole pixels.
            let line = crate::FontMetrics::new(&cx.theme().ui_font_family, cx.theme().ui_font_size, gpui::FontWeight::NORMAL, cx).height;
            assert_eq!(label.size.height, (3 * line + 2 * 13) as f32);
        });
    }

    #[gpui::test]
    fn a_long_word_makes_a_title_wider(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let layout = |word: &str, window: &mut Window, cx: &mut App| {
                let title = format!("Signed<br/><br/><span style=\"color: #808080\">Fingerprint:<br/>{word} and more<br/>By me</span>");
                let layout = TipLayout::new(&title.into(), false, None, None, None, None, window, cx);
                (f32::from(layout.width), layout.rich.expect("a label").lines)
            };
            let (width, lines) = layout("short", window, cx);
            assert!(width < 250.);
            assert_eq!(lines, 5);
            // A line break before an empty line is as wide as a space, others have no width.
            let (family, size) = (cx.theme().ui_font_family.clone(), cx.theme().ui_font_size);
            let plain = |title: &str| f32::from(TipLayout::new(&title.to_owned().into(), false, None, None, None, None, window, cx).width);
            let space = wrapped_text::break_width(&crate::fonts::ui_font(&family), size, window);
            assert!(space > 0.);
            assert_eq!(plain("a longer line<br>a line"), plain("a line<br><br>a longer line"));
            assert_eq!(plain("a longer line<br><br>a line"), plain("a line<br>a longer line") + space);
            let label = |text: &str| format!("<span>{text}</span>");
            assert_eq!(plain(&label("a longer line<br>a line")), plain(&label("a line<br><br>a longer line")));
            assert_eq!(plain(&label("a longer line<br><br>a line")), plain(&label("a line<br>a longer line")) + space);
            let word = "M".repeat(60);
            assert_eq!(plain(&label(&format!("{word} a<br><br>a"))), plain(&label(&format!("{word} a<br>a"))) + space);
            let (width, lines) = layout(&"M".repeat(60), window, cx);
            assert!(width > 300.);
            assert_eq!(lines, 6, "what is after the word goes to the next line");
        });
    }

    #[gpui::test]
    fn a_titles_lines_and_entities(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let lines = |not_html: bool, window: &mut Window, cx: &mut App| {
                let layout = TipLayout::new(&"a &lt; b<br/><br>c".into(), not_html, None, None, None, None, window, cx);
                layout.rows.into_iter().map(|row| row.text.to_string()).collect::<Vec<_>>()
            };
            assert_eq!(lines(false, window, cx), ["a < b", "", "c"]);
            assert_eq!(lines(true, window, cx), ["a &lt; b<br/><br>c"]);
        });
    }

    #[gpui::test]
    fn a_word_fits_with_the_space_after_it(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window();
        let cx = &mut cx;
        let lines = |text: String, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                let layout = TipLayout::new(&"".into(), false, None, None, Some(&text.into()), None, window, cx);
                layout.rows.into_iter().map(|row| row.text.to_string()).collect::<Vec<_>>()
            })
        };
        // As many letters as a line takes, each as wide as a space here.
        let letters = cx.update(|window, cx| {
            let theme = cx.theme();
            let font = crate::fonts::ui_font(&theme.ui_font_family);
            let widths = ["a", " "].map(|text| crate::text_metrics::java_text_width(text, &font, theme.ui_font_size, window));
            assert_eq!(widths[0], widths[1]);
            (250. / widths[0]) as usize
        });
        let start = "a".repeat(letters - 5);
        assert_eq!(lines(format!("{start} bbbb cc"), cx), [start.clone(), "bbbb cc".to_owned()]);
        assert_eq!(lines(format!("{start}  bbb cc"), cx), [format!("{start} bbb"), "cc".to_owned()]);
        assert_eq!(lines(format!("cc {start} bbb"), cx), ["cc".to_owned() + " " + &start, "bbb".to_owned()]);
    }
}
