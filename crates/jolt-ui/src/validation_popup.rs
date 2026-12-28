// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/ui/ComponentValidator.java
// - platform/platform-api/src/com/intellij/openapi/ui/cellvalidators/CellTooltipManager.java
// - platform/platform-impl/src/com/intellij/ui/popup/StackingPopupDispatcherImpl.java (dispatchKeyEvent)

//! The popup `ComponentValidator` shows over a component with a validation error or warning
//! while the component has the focus: the message in a pane of the error (or warning) colors,
//! 40 pixels in from the component's left and 6 above it, in a popup window of its own (it may
//! rise over the dialog's title) with a border of the same kind. It takes no focus. One whose
//! links do something ([`ValidationTooltip::on_link`]) stays for a moment, for the mouse to reach it.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gpui::{
    App, AppContext as _, Bounds, Context, DispatchPhase, FocusHandle, IntoElement, MouseDownEvent, MouseExitEvent, MouseMoveEvent,
    ParentElement, Pixels, Point, Render, SharedString, Styled, Subscription, Task, Window, canvas, div, point, px, size,
};

use crate::ActiveTheme;
use crate::html::{self, HtmlStyle};
use crate::popup_window::PopupHost;
use crate::wrapped_text::{self, Line, Run, WrappedText};

/// `ValidationTooltip.maxWidth`: a longer message wraps at this width.
const MAX_WIDTH: f32 = 384.;
/// `getBorder`: `ValidationTooltip.borderInsets`, else 4 and 8.
const INSET_Y: f32 = 4.;
const INSET_X: f32 = 8.;
/// `showPopup`: the popup's place from the component's visible rectangle.
const OFFSET_X: f32 = 40.;
const GAP_ABOVE: f32 = 6.;
/// `ide.tooltip.initialDelay.highlighter`: how long a tooltip with links stays after its component is left.
const LEAVE_DELAY: Duration = Duration::from_millis(150);

type OpenLink = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

struct ValidationPopup {
    text: Text,
    warning: bool,
    open: OpenLink,
    /// Of the tooltip that it belongs to.
    state: Weak<RefCell<TooltipState>>,
}

/// A message laid out.
#[derive(Clone)]
struct Text {
    runs: Vec<Run>,
    links: Vec<Option<SharedString>>,
    lines: Vec<Line>,
    width: f32,
}

/// The message, as HTML, and the popup's size (`convertMessage`: wider text is as wide as the maximum and wraps).
fn layout(message: &str, warning: bool, window: &Window, cx: &App) -> (Text, f32, f32) {
    let theme = cx.theme();
    let size = theme.ui_font_size;
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let style = HtmlStyle {
        bold: font.clone().bold(),
        font: font.clone(),
        color: colors(warning, cx).2,
        link: theme.color_or("Link.activeForeground", 0x548AF7),
    };
    let parts = |message: &str| -> (Vec<Run>, Vec<_>) { html::runs(message, &style).into_iter().map(|part| (part.run, part.link)).unzip() };
    let (mut runs, mut links) = parts(message);
    let mut width = wrapped_text::natural_width(&runs, size, window, cx);
    let is_wide = width > MAX_WIDTH;
    if is_wide {
        // `trimMessage`; the blank it adds at the end doesn't count in HTML.
        let clip = |word| crate::text_metrics::clip_string(word, MAX_WIDTH, &font, size, window);
        (runs, links) = parts(&message.split_whitespace().map(clip).collect::<Vec<_>>().join(" "));
        width = MAX_WIDTH;
    }
    let lines = wrapped_text::layout(&runs, if is_wide { MAX_WIDTH } else { f32::MAX }, size, true, window, cx);
    let height = wrapped_text::height(&lines);
    // `BasicTextUI.getPreferredSize` adds the caret's width to the text's.
    let popup_width = width + crate::text_metrics::TEXT_PANE_CARET_WIDTH + 2. * INSET_X;
    (Text { runs, links, lines, width }, popup_width, height + 2. * INSET_Y)
}

/// `JBUI.CurrentTheme.Validator`: the background, the border and the text.
fn colors(warning: bool, cx: &App) -> (gpui::Hsla, gpui::Hsla, gpui::Hsla) {
    let theme = cx.theme();
    if warning {
        (
            theme.color_or("ValidationTooltip.warningBackground", 0x44321D),
            theme.color_or("ValidationTooltip.warningBorderColor", 0x694820),
            theme.color_chain(&["ValidationTooltip.warningForeground", "EditorPane.foreground"], 0xD1D3D9),
        )
    } else {
        (
            theme.color_or("ValidationTooltip.errorBackground", 0x56272B),
            theme.color_or("ValidationTooltip.errorBorderColor", 0x80383E),
            theme.color_chain(&["ValidationTooltip.errorForeground", "EditorPane.foreground"], 0xD1D3D9),
        )
    }
}

impl ValidationPopup {
    /// Opens the popup of `tooltip` for a component whose top left is at `at` on the screen.
    fn open(tooltip: &ValidationTooltip, message: &str, warning: bool, at: Point<Pixels>, parent: &Window, cx: &mut App) -> PopupHost {
        let (text, width, height) = layout(message, warning, parent, cx);
        // A heavyweight popup (`ComponentValidator.createPopup`) with its own border color.
        let color = colors(warning, cx).1;
        let border = 2. * crate::popup_window::border_inset(crate::popup_window::content_border(Some(color), cx));
        let (open, owner) = (tooltip.open.clone(), parent.window_handle());
        let open: OpenLink = Rc::new(move |link, _, cx| {
            if let Some(open) = open.clone() {
                let link = link.clone();
                cx.defer(move |cx| drop(owner.update(cx, |_, window, cx| open(&link, window, cx))));
            }
        });
        let content = cx.new(|_| Self { text, warning, open, state: Rc::downgrade(&tooltip.state) });
        let mut bounds = Bounds::new(at, size(px(width + border), px(height + border)));
        bounds.origin = origin(bounds, warning, cx);
        PopupHost::open_with_border(content, bounds, Some(color), Some(owner), cx)
    }
}

/// Where a popup of these bounds goes whose text ends at their top left (`showPopup`).
fn origin(bounds: Bounds<Pixels>, warning: bool, cx: &App) -> Point<Pixels> {
    let border = crate::popup_window::content_border(Some(colors(warning, cx).1), cx);
    let height = bounds.size.height - px(2. * crate::popup_window::border_inset(border));
    crate::popup_window::shown_at(bounds.origin - point(px(0.), height), border)
}

impl Render for ValidationPopup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (background, border, _) = colors(self.warning, cx);
        // `ComponentValidator`'s popup shows its border in its own color: on the window in a
        // dark theme, else in the content (`popup_window`).
        let border = crate::popup_window::content_border(Some(border), cx);
        let Text { runs, links, lines, width } = self.text.clone();
        let text = WrappedText::new(runs, width, cx.theme().ui_font_size).laid_out(lines).links(links, self.open.clone());
        let content = div().absolute().left(px(INSET_X)).top(px(INSET_Y)).child(text);
        // `TipComponentMouseListener`.
        let state = self.state.clone();
        let mouse = canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                let left = state.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        TooltipState::mouse_over_popup(&state, bounds.contains(&event.position), cx);
                    }
                });
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        TooltipState::mouse_over_popup(&left, false, cx);
                    }
                });
            },
        );
        let content = crate::popup_window::bordered(border, content);
        div().size_full().relative().bg(background).child(content).child(mouse.absolute().inset_0())
    }
}

/// A component's validation popup as `ComponentValidator` keeps it: shown while a message is wanted, moved with the
/// component, replaced when the message changes and closed otherwise. Escape closes it before anything else gets the key
/// (`StackingPopupDispatcherImpl.dispatchKeyEvent`); then it stays away until the message changes.
#[derive(Clone)]
pub struct ValidationTooltip {
    state: Rc<RefCell<TooltipState>>,
    offset_x: f32,
    /// `withHyperlinkListener`.
    open: Option<OpenLink>,
}

impl Default for ValidationTooltip {
    fn default() -> Self {
        Self { state: Default::default(), offset_x: OFFSET_X, open: None }
    }
}

#[derive(Default)]
struct TooltipState {
    shown: Option<(String, bool)>,
    popup: Option<PopupHost>,
    keys: Option<Subscription>,
    /// What the component was like when last drawn ([`ValidationTooltip::over`]).
    text: String,
    focused: bool,
    is_wrong: bool,
    /// The mouse is over the component, and whether that shows the popup (`mouseEntered`).
    inside: bool,
    hovered: bool,
    /// Whether its component asked for it when last drawn, and what closes it a moment after that no longer does (`popupAlarm`).
    asked: bool,
    leaving: Option<Task<()>>,
    /// The mouse is over the popup.
    over_popup: bool,
    /// Where the table's cell is that it shows for ([`ValidationTooltip::over_cell`]).
    cell: Option<Point<Pixels>>,
}

impl TooltipState {
    /// `popup.cancel`: whether it was open.
    fn dismiss(&mut self, cx: &mut App) -> bool {
        let popup = self.popup.take();
        self.over_popup = false;
        if let Some(popup) = &popup {
            popup.close(cx);
        }
        popup.is_some()
    }

    /// The mouse comes over the popup or leaves it, which closes one whose component hasn't the focus.
    fn mouse_over_popup(this: &Weak<RefCell<Self>>, is_over: bool, cx: &mut App) {
        let Some(this) = this.upgrade() else { return };
        let mut this = this.borrow_mut();
        if this.popup.is_some() && std::mem::replace(&mut this.over_popup, is_over) && !is_over && !this.focused {
            this.dismiss(cx);
        }
    }

    /// `showPopup`: one that was closed may show again.
    fn show_again(&mut self) {
        if self.popup.is_none() {
            self.shown = None;
        }
    }
}

impl ValidationTooltip {
    /// One level with its component's left (`NewItemSimplePopupPanel.setMessage`).
    pub fn at_left() -> Self {
        Self { offset_x: 0., ..Default::default() }
    }

    /// What a click on a link of its message does, given the component's window (`withHyperlinkListener`).
    pub fn on_link(self, open: impl Fn(&SharedString, &mut Window, &mut App) + 'static) -> Self {
        Self { open: Some(Rc::new(open)), ..self }
    }

    /// `hidePopup`: one with links stays until the mouse had the time to come over it, and as long as it is there.
    fn stays(&self, asked: bool, wrong: Option<&(String, bool)>, cx: &mut App) -> bool {
        let mut state = self.state.borrow_mut();
        let was_asked = std::mem::replace(&mut state.asked, asked);
        if self.open.is_none() || state.popup.is_none() {
            state.leaving = None;
            return false;
        }
        if was_asked && !asked {
            let this = Rc::downgrade(&self.state);
            state.leaving = Some(cx.spawn(async move |cx| {
                cx.background_executor().timer(LEAVE_DELAY).await;
                cx.update(|cx| {
                    if let Some(this) = this.upgrade()
                        && !this.borrow().over_popup
                    {
                        this.borrow_mut().dismiss(cx);
                    }
                });
            }));
        }
        state.shown.as_ref() == wrong
    }

    /// `installOn`: goes over the component, `top_inset` high at its top, and shows what is wrong with it (the message and
    /// whether that only warns) while it has the focus or the mouse enters it, until Escape or a press elsewhere
    /// (`setCancelOnMouseOutCallback`). It is checked again as `text` changes (`andRegisterOnDocumentListener`).
    pub fn over(&self, wrong: Option<(String, bool)>, focus: FocusHandle, text: &str, top_inset: f32) -> impl IntoElement + use<> {
        let (tooltip, text) = (self.clone(), text.to_owned());
        let state = self.state.clone();
        canvas(
            move |bounds, window, cx| {
                let focused = crate::popup_window::contains_focus(&focus, window, cx);
                let shows = {
                    let mut state = tooltip.state.borrow_mut();
                    if state.text != text || focused && !state.focused {
                        state.show_again();
                    }
                    // `focusLost` hides it, though the mouse may be over the component.
                    state.hovered &= focused || !state.focused;
                    state.is_wrong = wrong.is_some();
                    (state.text, state.focused) = (text, focused);
                    focused || state.hovered
                };
                let shows = tooltip.stays(shows, wrong.as_ref(), cx) || shows;
                tooltip.show(wrong.filter(|_| shows), bounds.origin, top_inset, window, cx);
            },
            move |bounds, (), window, _| {
                let (pressed, moved, left) = (state.clone(), state.clone(), state);
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && !bounds.contains(&event.position) {
                        pressed.borrow_mut().dismiss(cx);
                    }
                });
                let entered = |state: &RefCell<TooltipState>, inside: bool, window: &mut Window| {
                    let mut state = state.borrow_mut();
                    if state.inside != inside {
                        (state.inside, state.hovered) = (inside, inside);
                        if inside {
                            state.show_again();
                        }
                        if state.is_wrong {
                            window.refresh();
                        }
                    }
                };
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                    if phase == DispatchPhase::Capture {
                        entered(&moved, bounds.contains(&event.position), window);
                    }
                });
                window.on_mouse_event(move |_: &MouseExitEvent, phase, window, _| {
                    if phase == DispatchPhase::Capture {
                        entered(&left, false, window);
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// Shows `wanted` (the message and whether it warns) for a component at `origin` in `parent`,
    /// or nothing.
    pub fn show(&self, wanted: Option<(String, bool)>, origin: Point<Pixels>, top_inset: f32, parent: &Window, cx: &mut App) {
        let at = parent.bounds().origin + origin + point(px(self.offset_x), px(top_inset - GAP_ABOVE));
        let mut state = self.state.borrow_mut();
        if state.shown == wanted {
            // `componentMoved`.
            if let Some((popup, (_, warning))) = state.popup.as_ref().zip(wanted) {
                let size = popup.bounds().size;
                popup.place(Bounds::new(self::origin(Bounds::new(at, size), warning, cx), size), cx);
            }
            return;
        }
        state.dismiss(cx);
        state.keys = None;
        state.shown = wanted.clone();
        let Some((message, warning)) = wanted else { return };
        state.popup = Some(ValidationPopup::open(self, &message, warning, at, parent, cx));
        let (window, this) = (parent.window_handle(), Rc::downgrade(&self.state));
        state.keys = Some(cx.intercept_keystrokes(move |event, pressed, cx| {
            // `AbstractPopup.isCloseRequest`.
            let closes = event.keystroke.key == "escape" && !event.keystroke.modifiers.modified();
            if closes && pressed.window_handle() == window && this.upgrade().is_some_and(|state| state.borrow_mut().dismiss(cx)) {
                cx.stop_propagation();
            }
        }));
    }

    /// `CellTooltipManager.handleMouseEvent`: the mouse moves in a table, over a cell at a place in the window with something wrong with
    /// it, `top_inset` high at its top, or over none. One that was closed shows again.
    pub fn over_cell(&self, cell: Option<((String, bool), Point<Pixels>)>, top_inset: f32, parent: &Window, cx: &mut App) {
        let (wrong, origin) = cell.unzip();
        let shown = {
            let mut state = self.state.borrow_mut();
            state.show_again();
            state.shown.clone()
        };
        if self.stays(wrong.is_some(), wrong.as_ref().or(shown.as_ref()), cx) && wrong.is_none() {
            return;
        }
        let before = std::mem::replace(&mut self.state.borrow_mut().cell, origin);
        let moves = wrong.is_some() && wrong == shown;
        if moves && before == origin {
            return;
        }
        // One that goes on to another cell with the same message leaves out the cell's inset.
        let top_inset = if moves { 0. } else { top_inset };
        self.show(wrong, origin.unwrap_or_default(), top_inset, parent, cx);
    }

    /// Where its popup is on the screen, while it shows.
    #[cfg(test)]
    pub(crate) fn popup_bounds(&self) -> Option<Bounds<Pixels>> {
        self.state.borrow().popup.as_ref().map(PopupHost::bounds)
    }

    /// Another one whose messages' links do the same.
    pub fn with_same_links(&self) -> Self {
        Self { state: Default::default(), offset_x: self.offset_x, open: self.open.clone() }
    }

    /// Closes the popup, as its dialog closes.
    pub fn close(&self, cx: &mut App) {
        let mut state = self.state.borrow_mut();
        state.dismiss(cx);
        (state.shown, state.keys) = (None, None);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{InteractiveElement as _, Modifiers, MouseButton, TestAppContext, VisualTestContext};

    use super::*;

    struct Field {
        tooltip: ValidationTooltip,
        focus: FocusHandle,
        other: FocusHandle,
        followed: Rc<RefCell<Vec<SharedString>>>,
    }

    const MESSAGE: &str = "Too short.<br/>See the <a href=\"#rules\">rules for names</a>";

    impl Render for Field {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let tooltip = self.tooltip.over(Some((MESSAGE.into(), false)), self.focus.clone(), "abc", 0.);
            let field = div().absolute().left(px(20.)).top(px(120.)).w(px(200.)).h(px(30.)).track_focus(&self.focus).child(tooltip);
            div().size_full().child(field).child(div().track_focus(&self.other))
        }
    }

    struct Fixture {
        field: gpui::Entity<Field>,
        cx: VisualTestContext,
    }

    const IN_FIELD: Point<Pixels> = point(px(70.), px(130.));
    const OUTSIDE: Point<Pixels> = point(px(70.), px(300.));

    impl Fixture {
        fn new(links: bool, cx: &mut TestAppContext) -> Self {
            cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
            let (field, mut cx) = cx.add_window_view(|_, cx| {
                let followed = Rc::<RefCell<Vec<_>>>::default();
                let (to, tooltip) = (followed.clone(), ValidationTooltip::default());
                let tooltip = if links { tooltip.on_link(move |link, _, _| to.borrow_mut().push(link.clone())) } else { tooltip };
                Field { tooltip, focus: cx.focus_handle(), other: cx.focus_handle(), followed }
            });
            cx.update(|window, _| window.activate_window());
            Self { field, cx }
        }

        fn mouse(&mut self, at: Point<Pixels>) {
            self.cx.simulate_mouse_move(at, None, Modifiers::none());
            self.cx.run_until_parked_with_frame();
        }

        fn focus(&mut self, on_field: bool) {
            self.field.update_in(&mut self.cx, |field, window, cx| {
                window.focus(if on_field { &field.focus } else { &field.other }, cx);
                cx.notify();
            });
            self.cx.run_until_parked_with_frame();
        }

        fn wait(&mut self, milliseconds: u64) {
            self.cx.advance_clock(Duration::from_millis(milliseconds));
            self.cx.run_until_parked_with_frame();
        }

        fn popup(&self) -> Option<gpui::WindowHandle<ValidationPopup>> {
            self.cx.windows().iter().find_map(|window| window.downcast())
        }

        fn is_open(&self) -> bool {
            self.popup().is_some()
        }

        fn in_popup(&mut self) -> VisualTestContext {
            VisualTestContext::from_window(self.popup().expect("the popup").into(), &self.cx)
        }

        fn mouse_in_popup(&mut self, at: Point<Pixels>) {
            self.in_popup().simulate_mouse_move(at, None, Modifiers::none());
            self.cx.run_until_parked_with_frame();
        }

        fn leave_popup(&mut self) {
            let event = MouseExitEvent { position: point(px(-5.), px(-5.)), pressed_button: None, modifiers: Modifiers::none() };
            self.in_popup().simulate_event(event);
            self.cx.run_until_parked_with_frame();
        }
    }

    #[gpui::test]
    fn one_with_links_waits_for_the_mouse(cx: &mut TestAppContext) {
        let mut field = Fixture::new(true, cx);
        assert!(!field.is_open());
        field.mouse(IN_FIELD);
        assert!(field.is_open());
        field.mouse(OUTSIDE);
        assert!(field.is_open());
        field.wait(100);
        assert!(field.is_open());
        field.wait(60);
        assert!(!field.is_open());

        field.mouse(IN_FIELD);
        field.mouse(OUTSIDE);
        field.mouse_in_popup(point(px(20.), px(10.)));
        field.wait(300);
        assert!(field.is_open());
        field.leave_popup();
        assert!(!field.is_open());

        // Coming back in that time doesn't keep it.
        field.mouse(IN_FIELD);
        field.mouse(OUTSIDE);
        field.mouse(IN_FIELD);
        field.wait(160);
        assert!(!field.is_open());
    }

    #[gpui::test]
    fn the_focus_keeps_one_with_links(cx: &mut TestAppContext) {
        let mut field = Fixture::new(true, cx);
        field.focus(true);
        assert!(field.is_open());
        field.mouse(IN_FIELD);
        field.mouse(OUTSIDE);
        field.mouse_in_popup(point(px(20.), px(10.)));
        field.leave_popup();
        field.wait(300);
        assert!(field.is_open());

        let height = field.popup().unwrap().update(&mut field.cx, |_, window, _| window.bounds().size.height).unwrap();
        let link = point(px(100.), height - px(12.));
        field.mouse_in_popup(link);
        field.in_popup().simulate_mouse_down(link, MouseButton::Left, Modifiers::none());
        field.in_popup().simulate_mouse_up(link, MouseButton::Left, Modifiers::none());
        let followed = field.field.read_with(&field.cx, |field, _| field.followed.take());
        assert_eq!(followed, ["#rules"]);
        assert!(field.is_open());

        field.leave_popup();
        field.focus(false);
        assert!(field.is_open());
        field.wait(160);
        assert!(!field.is_open());
    }

    #[gpui::test]
    fn one_without_links_closes_at_once(cx: &mut TestAppContext) {
        let mut field = Fixture::new(false, cx);
        field.mouse(IN_FIELD);
        assert!(field.is_open());
        field.mouse(OUTSIDE);
        assert!(!field.is_open());
        field.focus(true);
        assert!(field.is_open());
        field.focus(false);
        assert!(!field.is_open());
    }

    #[gpui::test]
    fn long_messages_wrap(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window().clone();
        cx.update(|window, cx| {
            let around = crate::text_metrics::TEXT_PANE_CARET_WIDTH + 2. * INSET_X;
            let (text, width, _) = layout("Name cannot be empty", false, window, cx);
            assert_eq!(text.lines.len(), 1);
            assert!(width < MAX_WIDTH);
            // One that wraps is as wide as may be, whatever its lines are.
            let (text, width, _) = layout(&"wrapped ".repeat(20), false, window, cx);
            assert!(text.lines.len() > 1);
            assert_eq!(width, MAX_WIDTH + around);
            // A word that has no room on a line loses its end.
            let (text, width, _) = layout(&format!("Cannot find {}", "folder/".repeat(40)), false, window, cx);
            assert_eq!((text.lines.len(), width), (2, MAX_WIDTH + around));
            assert!(text.lines[1].pieces.last().is_some_and(|piece| piece.text.ends_with("...")));
        });
    }
}
