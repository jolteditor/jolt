// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/openapi/editor/EditorMouseHoverPopupManager.java
// - platform/lang-impl/src/com/intellij/openapi/editor/HoverPopupContext.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (createEditorMouseEvent)
// - platform/platform-impl/src/com/intellij/ui/popup/PopupFactoryImpl.java (getVisibleBestPopupLocation)

//! A popup with the message of the problem under the mouse, or at the caret, and the documentation of
//! what is there.

use std::ops::Range;
use std::time::{Duration, Instant};

use jolt_ui::documentation_pane::Documentation;
use jolt_ui::highlight_hover_popup::{self, Contents, Fix, MouseMovementTracker, PopupEvent, SHOW_ACTIONS, ShownPopup};
use jolt_ui::popup_menu::ActionKeystrokes;
use jolt_ui::popup_window;

use super::context_actions::{ContextAction, ShowQuickFixes};
use super::*;
use crate::settings::CodeEditingSettings;

/// How long the mouse rests before the documentation is asked for, within that delay.
const REQUEST_DELAY: Duration = Duration::from_millis(100);
/// How long a problem's message then waits for the documentation and its quick fix (`DEFAULT_UI_RESPONSE_TIMEOUT`).
const DOCUMENTATION_WAIT: Duration = Duration::from_millis(300);

/// The documentation of the text in `range`.
#[derive(Clone, Debug, PartialEq)]
pub struct HoverDocumentation {
    pub range: Range<usize>,
    pub documentation: Documentation,
}

/// Finds the documentation of what is at an offset, if there is anyone to ask.
pub type DocumentationProvider = Rc<dyn Fn(usize, &mut App) -> Option<gpui::Task<Option<HoverDocumentation>>>>;

/// The popup shown and the one to come.
#[derive(Default)]
pub(super) struct HoverPopups {
    current: Option<Current>,
    /// The popup shows after a while on the problem (`myAlarm`).
    pending: Option<Pending>,
    provider: Option<DocumentationProvider>,
    tracker: MouseMovementTracker,
    /// The mouse has just come into the editor, perhaps as a popup over it closed (`mySkipNextMovement`).
    skip_next_movement: bool,
}

struct Pending {
    /// The text it is for.
    element: Range<usize>,
    _task: gpui::Task<()>,
    /// Any key stops it.
    _keys: gpui::Subscription,
}

/// Its characters and its tooltip.
pub(super) type Problem = (Range<usize>, SharedString);

/// Where the error stripe's popup is on the screen, and whether moving the mouse leaves it.
pub(super) struct StripePopup {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) keep: bool,
}

/// The first quick fix of the problem shown.
#[derive(Default)]
enum FirstFix {
    #[default]
    None,
    Loading(gpui::Task<Option<ContextAction>>),
    Found(ContextAction),
}

impl FirstFix {
    fn of(found: Option<ContextAction>) -> Self {
        found.map_or(Self::None, Self::Found)
    }

    /// Waits for it, but not for long.
    async fn within(asked: Option<gpui::Task<Option<ContextAction>>>, wait: Duration, executor: &gpui::BackgroundExecutor) -> Self {
        let Some(mut asked) = asked else { return Self::None };
        match gpui::FutureExt::with_timeout(&mut asked, wait, executor).await {
            Ok(found) => Self::of(found),
            Err(_) => Self::Loading(asked),
        }
    }
}

/// What a popup is for.
struct Hover {
    offset: usize,
    documentation: Option<HoverDocumentation>,
    fix: FirstFix,
    /// Moving the mouse leaves it.
    keep: bool,
    /// The error stripe's problems, and the place at its side.
    stripe: Option<(Problem, Point<Pixels>)>,
    /// It has the focus, as the popup it replaces did.
    focused: bool,
}

impl Hover {
    fn at(offset: usize) -> Self {
        Self { offset, documentation: None, fix: FirstFix::None, keep: false, stripe: None, focused: false }
    }
}

/// `HoverPopupContext` with its popup.
struct Current {
    popup: ShownPopup,
    offset: usize,
    documentation: Option<HoverDocumentation>,
    fix: Option<ContextAction>,
    /// Shows the fix once it is found.
    _loading: Option<gpui::Task<()>>,
    problem: Option<Problem>,
    /// The text it is for.
    element: Range<usize>,
    /// Moving the mouse leaves it (`keepPopupOnMouseMove`).
    keep: bool,
    stripe: Option<(Problem, Point<Pixels>)>,
    /// Where the view was: scrolling closes it (`MyVisibleAreaListener`).
    scroll: Point<Pixels>,
    _closing: Vec<gpui::Subscription>,
}

/// The editor whose popup shows: there is one at a time (`EditorMouseHoverPopupManager.myCurrentEditor`).
#[derive(Default)]
struct HoverOwner(Option<gpui::WeakEntity<Editor>>);

impl gpui::Global for HoverOwner {}

impl Editor {
    /// The mouse moves over another editor than the popup's: it closes, unless the mouse goes to it. Whether it does.
    fn leave_other_hover(&mut self, location: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let owner = cx.default_global::<HoverOwner>().0.clone().and_then(|owner| owner.upgrade());
        let Some(owner) = owner.filter(|owner| *owner != cx.entity()) else { return false };
        owner.update(cx, |owner, cx| {
            let Some(current) = &owner.hover.current else { return false };
            let tolerance = px((owner.metrics(cx).line_height / 3) as f32);
            let target = current.popup.bounds().dilate(tolerance);
            let stays = current.keep || owner.hover.tracker.is_moving_towards(location, Some(target));
            if !stays {
                owner.close_hover(cx);
            }
            stays
        })
    }

    /// `handleMouseMoved`.
    pub(super) fn on_hover_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The scroll bar is another component.
        if self.kind.error_stripe_visible() && self.stripe.read(cx).bounds().contains(&event.position) {
            return;
        }
        if std::mem::take(&mut self.hover.skip_next_movement) || self.hover.current.as_ref().is_some_and(|current| current.keep) {
            self.hover.pending = None;
            return;
        }
        // `getCurrentHintBounds`, with a tolerance around it.
        let tolerance = px((self.metrics(cx).line_height / 3) as f32);
        let target = self.hover.current.as_ref().map(|current| current.popup.bounds().dilate(tolerance));
        if self.hover.tracker.is_moving_towards(window.bounds().origin + event.position, target) {
            self.hover.pending = None;
            return;
        }
        if self.leave_other_hover(window.bounds().origin + event.position, cx) || self.hover_hint(event, window, cx) {
            self.hover.pending = None;
            return;
        }
        // `isPopupDisabled`: another app, or a popup, has the focus, or a menu shows.
        let is_disabled = !window.is_window_active() || jolt_ui::popup_menu::is_any_open(cx);
        let offset = Some(event)
            .filter(|event| !is_disabled && event.pressed_button.is_none() && !event.modifiers.modified())
            .and_then(|event| self.offset_under(event.position, window, cx));
        let Some(offset) = offset else { return self.close_hover(cx) };
        let (problem, element) = (self.problem_at(offset, cx), self.hovered_word(offset));
        let settings = CodeEditingSettings::get(cx);
        let provider = self.hover.provider.clone().filter(|_| element.is_some() && settings.documentation_on_hover);
        let delay = Duration::from_millis(settings.tooltip_delay.into());
        if problem.is_none() && provider.is_none() {
            return self.close_hover(cx);
        }
        let element = element.unwrap_or(offset..offset);
        if let Some(current) = &self.hover.current {
            if current.problem == problem && (current.element.start..=current.element.end).contains(&offset) {
                self.hover.pending = None;
                return;
            }
            // Another place in the same problem changes the popup, and another problem closes it
            // (`HoverPopupContext.Relation`).
            if problem.is_none() || current.problem != problem {
                self.close_popup(cx);
            }
        }
        if self.hover.pending.as_ref().is_some_and(|pending| pending.element == element && !element.is_empty() && provider.is_some()) {
            // IntelliJ waits from the last movement on; moving within a word needs no new request.
            return;
        }
        let task = cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            executor.timer(REQUEST_DELAY.min(delay)).await;
            let asked = cx.update(|_, cx| provider.and_then(|provider| provider(offset, cx))).ok().flatten();
            let fix = this.update(cx, |this, cx| this.first_fix(offset, cx)).ok().flatten();
            executor.timer(delay.saturating_sub(REQUEST_DELAY)).await;
            let waiting = Instant::now();
            let documentation = match asked {
                Some(asked) if problem.is_none() => asked.await,
                Some(asked) => gpui::FutureExt::with_timeout(asked, DOCUMENTATION_WAIT, &executor).await.ok().flatten(),
                None => None,
            };
            let fix = FirstFix::within(fix, DOCUMENTATION_WAIT.saturating_sub(waiting.elapsed()), &executor).await;
            let hover = Hover { documentation, fix, ..Hover::at(offset) };
            this.update_in(cx, |this, window, cx| this.show_hover(hover, window, cx)).ok();
        });
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |_, _, cx| drop(this.update(cx, |this, _| this.hover.pending = None)));
        self.hover.pending = Some(Pending { element, _task: task, _keys: keys });
    }

    /// Asks `provider` for the documentation of what the mouse is over.
    pub fn set_documentation_provider(&mut self, provider: Option<DocumentationProvider>) {
        self.hover.provider = provider;
    }

    /// What finds documentation here.
    pub fn documentation_provider(&self) -> Option<DocumentationProvider> {
        self.hover.provider.clone()
    }

    /// The word at `offset`, or the character that isn't a space.
    fn hovered_word(&self, offset: usize) -> Option<Range<usize>> {
        let position = self.position_of(offset);
        let line: Vec<char> = self.document.line(position.line).chars().collect();
        let is_word = |index: usize| line.get(index).is_some_and(|c| c.is_alphanumeric() || *c == '_');
        let column = position.column;
        let (mut start, mut end) = (column, column);
        while start > 0 && is_word(start - 1) {
            start -= 1;
        }
        while is_word(end) {
            end += 1;
        }
        if start == end {
            let shown = |index: usize| line.get(index).is_some_and(|c| !c.is_whitespace());
            start = if shown(column) { column } else { column.checked_sub(1).filter(|before| shown(*before))? };
            end = start + 1;
        }
        Some(offset - column + start..offset - column + end)
    }

    /// The mouse came into the editor or left it (`MyEditorMouseEventListener`).
    pub(super) fn on_hover_change(&mut self, inside: &bool, _: &mut Window, _: &mut Context<Self>) {
        self.hover.pending = None;
        self.hover.skip_next_movement = *inside && self.hover.current.is_some();
    }

    /// The offset nearest to `point` if that is over text (`EditorMouseEvent.isOverText`: not past a
    /// line's end by more than half a column).
    pub(super) fn offset_under(&self, point: Point<Pixels>, window: &Window, cx: &App) -> Option<usize> {
        let bounds = self.painted.get();
        let gutter = self.gutter(cx);
        // Nor over what is folded (`getCollapsedFoldRegion`).
        if !bounds.contains(&point) || point.x < self.text_left(bounds, &gutter, cx) || self.placeholder_at(point, window, cx).is_some() {
            return None;
        }
        let metrics = self.metrics(cx);
        let line = ((point.y - bounds.origin.y + self.scroll.y) / metrics.line_height_px()).floor() as usize;
        let projection = self.projection(cx);
        let document = projection.as_ref().map_or(&self.document, |projection| &projection.doc);
        if line >= document.line_count() {
            return None;
        }
        if self.is_over_hint(point, window, cx) || projection.as_ref().is_some_and(|view| view.is_empty_row(line)) {
            return None;
        }
        let position = self.position_at(point, window, cx);
        let visual = projection.as_ref().map_or(position, |projection| projection.visual(position));
        let past = point.x - self.x_of(visual, window, cx);
        (visual.column < document.line_len(line) || f32::from(past) < metrics.space_width / 2.).then(|| self.char_index(position))
    }

    /// Shows documentation of something at an offset that is no text.
    pub(super) fn show_documentation_at(
        &mut self,
        offset: usize,
        documentation: Documentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let documentation = Some(HoverDocumentation { range: offset..offset, documentation });
        self.show_hover(Hover { documentation, ..Hover::at(offset) }, window, cx);
    }

    /// The place in the window of a visual position's left (`visualPositionToXY`).
    pub(super) fn x_of(&self, position: Position, window: &Window, cx: &App) -> Pixels {
        let bounds = self.painted.get();
        let metrics = self.metrics(cx);
        let projection = self.projection(cx);
        let document = projection.as_ref().map_or(&self.document, |projection| &projection.doc);
        let (font, size) = self.font(cx);
        let left = self.text_left(bounds, &self.gutter(cx), cx) - self.scroll.x;
        left + x_for_column(document, position.line, position.column, &metrics, font, size, self.gaps(position.line, cx), window)
    }

    /// `showInfoTooltip`: shows the problem at an offset, its quick fix and the documentation.
    fn show_hover(&mut self, hover: Hover, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popup(cx);
        let Hover { offset, documentation, fix, keep, stripe, focused } = hover;
        // `forceShowing`: one asked for by a key shows anyway.
        if !keep && jolt_ui::popup_menu::is_any_open(cx) {
            return;
        }
        let problem = stripe.as_ref().map(|(problem, _)| problem.clone()).or_else(|| self.problem_at(offset, cx));
        if problem.is_none() && documentation.is_none() {
            return;
        }
        let found = documentation.as_ref().map(|found| found.range.clone()).filter(|range| !range.is_empty());
        let element = found.or_else(|| self.hovered_word(offset)).unwrap_or(offset..offset);
        // `HoverPopupContext.getPopupPosition`: without a problem, at the element's start on the line.
        let (target, end) = match &problem {
            Some(problem) => (offset, problem.0.end),
            None if self.position_of(element.start).line == self.position_of(offset).line => (element.start, element.start),
            None => (offset, offset),
        };
        let (x, line) = self.problem_position(target, end, window, cx);
        let bounds = self.painted.get();
        let line_height = self.metrics(cx).line_height_px();
        let top = bounds.origin.y + line_height * line as f32 - self.scroll.y;
        let mut at = point(x.floor(), top + line_height);
        // `guessBestPopupLocation`: in the middle of a view that doesn't show the place.
        if !bounds.contains(&at) && !bounds.contains(&point(at.x, top)) {
            let left = self.text_left(bounds, &self.gutter(cx), cx);
            at = point(left + (bounds.right() - left) / 3., bounds.origin.y + bounds.size.height / 2.);
        }
        let this = cx.weak_entity();
        let owner = window.window_handle();
        let on_event = Rc::new(move |event, cx: &mut App| {
            let this = this.clone();
            // Once the popup's own window is done with the event.
            cx.defer(move |cx| drop(owner.update(cx, |_, window, cx| this.update(cx, |this, cx| this.on_popup_event(event, window, cx)))));
        });
        let shown_fix = match &fix {
            FirstFix::None => None,
            FirstFix::Loading(_) => Some(Fix::Loading),
            FirstFix::Found(action) => Some(Fix::Found(action.text.clone())),
        };
        let contents = Contents {
            message: problem.as_ref().map(|problem| problem.1.as_ref()),
            fix: shown_fix.as_ref(),
            shows_fix: ShowQuickFixes::get(cx),
            documents_on_hover: CodeEditingSettings::get(cx).documentation_on_hover,
            documentation: documentation
                .as_ref()
                .map(|found| (&found.documentation, highlighting::code_spans as highlight_hover_popup::Highlight)),
        };
        let place = match stripe {
            Some((_, at)) => highlight_hover_popup::Place::LeftOf(at),
            None => highlight_hover_popup::Place::Under { at, line_height },
        };
        let popup = highlight_hover_popup::show(&contents, place, on_event, window, cx);
        if focused {
            popup.focus(cx);
        }
        let shown_at = popup.bounds();
        self.hover.tracker.reset();
        // Any key (`MyActionListener`, `beforeEditorTyping`, Escape) and another window taking the focus.
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let handled = this.update(cx, |this, cx| {
                // It takes those in its own window itself (`contextPopup == currentHint`).
                if this.hover.current.as_ref().is_some_and(|current| current.popup.is_in(window.window_handle(), cx)) {
                    return false;
                }
                let handled = window.window_handle() == owner && this.on_popup_key(&event.keystroke, window, cx);
                if !handled {
                    this.close_hover(cx);
                }
                handled
            });
            if handled.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        let has_focus = |this: &Self, cx: &mut App| this.hover.current.as_ref().is_some_and(|current| current.popup.has_focus(cx));
        let activation = popup_window::close_unless_focused(window, cx, has_focus, Self::close_hover);
        let blur = cx.on_release(|this, cx| {
            if let Some(current) = this.hover.current.take() {
                current.popup.close(cx);
            }
        });
        let (fix, loading) = match fix {
            FirstFix::None => (None, None),
            FirstFix::Found(action) => (Some(action), None),
            FirstFix::Loading(asked) => {
                let show = cx.spawn_in(window, async move |this, cx| {
                    let found = asked.await;
                    // The popup owns this task: what replaces the popup starts once it is done.
                    this.update_in(cx, |_, window, cx| {
                        cx.defer_in(window, |this, window, cx| this.reload_hover(FirstFix::of(found), window, cx));
                    })
                    .ok();
                });
                (None, Some(show))
            }
        };
        let owner = HoverOwner(Some(cx.weak_entity()));
        cx.set_global(owner);
        self.hover.current = Some(Current {
            popup,
            offset,
            documentation,
            fix,
            _loading: loading,
            problem,
            element,
            keep,
            stripe,
            scroll: self.scroll,
            _closing: vec![keys, activation, blur],
        });
        self.give_way_to(shown_at, cx);
        cx.notify();
    }

    /// `TooltipReloader.reload`: shows the popup anew with this fix.
    fn reload_hover(&mut self, fix: FirstFix, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Current { popup, offset, documentation, keep, stripe, .. }) = self.hover.current.take() {
            let focused = popup.has_focus(cx);
            self.show_hover(Hover { offset, documentation, fix, keep, stripe, focused }, window, cx);
            popup.close(cx);
        }
    }

    fn on_popup_event(&mut self, event: PopupEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // `myKeepPopupOnMouseMove`.
            PopupEvent::Pressed => {
                if let Some(current) = &mut self.hover.current {
                    current.keep = true;
                }
            }
            PopupEvent::LinkOpened | PopupEvent::Closed => self.close_hover(cx),
            PopupEvent::ShowOnHover(shown) => CodeEditingSettings::show_documentation_on_hover(shown, cx),
            PopupEvent::RunFix => self.run_first_fix(window, cx),
            PopupEvent::ShowActions => self.show_actions_of_problem(window, cx),
            PopupEvent::ShowFixes(shown) => {
                ShowQuickFixes::set(shown, cx);
                let Some(current) = &mut self.hover.current else { return };
                let (offset, fix) = (current.offset, current.fix.take());
                let fix = match fix {
                    Some(fix) => FirstFix::Found(fix),
                    None => self.first_fix(offset, cx).map_or(FirstFix::None, FirstFix::Loading),
                };
                self.reload_hover(fix, window, cx);
            }
        }
    }

    /// The keys of the popup's menu, and its shortcuts while it shows a quick fix
    /// (`runActionCustomShortcutSet`); whether `key` was one.
    fn on_popup_key(&mut self, key: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.hover.current.as_ref().is_some_and(|current| current.popup.key(key, cx)) {
            return true;
        }
        if !ShowQuickFixes::get(cx) || self.hover.current.as_ref().is_none_or(|current| current.fix.is_none()) {
            return false;
        }
        let alt_shift = gpui::Modifiers { alt: true, shift: true, ..Default::default() };
        if key.key == "enter" && key.modifiers == alt_shift {
            self.run_first_fix(window, cx);
            true
        } else if ActionKeystrokes::matches(SHOW_ACTIONS, key, cx) {
            self.show_actions_of_problem(window, cx);
            true
        } else {
            false
        }
    }

    fn run_first_fix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.hover.current.take() else { return };
        current.popup.close(cx);
        let (Some((range, _)), Some(fix)) = (current.problem, current.fix) else { return };
        self.go_to_problem(&range, cx);
        // It may change this editor.
        window.defer(cx, move |window, cx| (fix.run)(window, cx));
    }

    fn show_actions_of_problem(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.hover.current.take() else { return };
        current.popup.close(cx);
        if let Some((range, _)) = current.problem {
            self.show_all_actions(&range, window, cx);
        }
    }

    /// `HoverPopupContext.getPopupPosition`: at the offset, on the problem's last line, or on the line
    /// before where the last one ends left of it; as a place in the window and a visual line.
    fn problem_position(&self, offset: usize, end: usize, window: &Window, cx: &App) -> (Pixels, usize) {
        let projection = self.projection(cx);
        let visual = |offset| {
            let position = self.position_of(offset);
            projection.as_ref().map_or(position, |projection| projection.visual(position))
        };
        let (target, end) = (visual(offset), visual(end.min(self.document.len_chars())));
        let x = self.x_of(target, window, cx);
        let line = match end.line {
            line if line <= target.line => target.line,
            line if self.x_of(end, window, cx) > x => line,
            line => line - 1,
        };
        (x, line)
    }

    /// `ShowErrorDescriptionAction`: the problem at the caret.
    pub(super) fn show_error_description(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hover.pending = None;
        let offset = self.caret_offset();
        let hover = move |fix| Hover { fix, keep: true, ..Hover::at(offset) };
        let Some(asked) = self.first_fix(offset, cx) else { return self.show_hover(hover(FirstFix::None), window, cx) };
        let task = cx.spawn_in(window, async move |this, cx| {
            let fix = FirstFix::within(Some(asked), DOCUMENTATION_WAIT, &cx.background_executor().clone()).await;
            this.update_in(cx, |this, window, cx| this.show_hover(hover(fix), window, cx)).ok();
        });
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |_, _, cx| drop(this.update(cx, |this, _| this.hover.pending = None)));
        self.hover.pending = Some(Pending { element: offset..offset, _task: task, _keys: keys });
    }

    /// The popup of the error stripe while it shows.
    pub(super) fn stripe_popup(&self) -> Option<StripePopup> {
        let current = self.hover.current.as_ref().filter(|current| current.stripe.is_some())?;
        Some(StripePopup { bounds: current.popup.bounds(), keep: current.keep })
    }

    /// Whether the mouse, at `location` on the screen, goes to a popup there.
    pub(super) fn is_moving_to_popup(&mut self, location: Point<Pixels>, popup: Bounds<Pixels>) -> bool {
        self.hover.tracker.is_moving_towards(location, Some(popup))
    }

    pub(super) fn is_hover_shown(&self) -> bool {
        self.hover.current.is_some()
    }

    pub(super) fn awaits_popup(&self) -> bool {
        self.hover.pending.is_some()
    }

    /// `showTooltipByMouseMove`: the problems of the error stripe's marks, left of a place in it.
    pub(super) fn show_stripe_tooltip(
        &mut self,
        problem: Problem,
        fixable: bool,
        left_of: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_hover(cx);
        let offset = problem.0.start;
        let hover = move |fix| Hover { fix, stripe: Some((problem, left_of)), ..Hover::at(offset) };
        let asked = if fixable { self.first_fix(offset, cx) } else { None };
        let Some(asked) = asked else { return self.show_hover(hover(FirstFix::None), window, cx) };
        let task = cx.spawn_in(window, async move |this, cx| {
            let fix = FirstFix::within(Some(asked), DOCUMENTATION_WAIT, &cx.background_executor().clone()).await;
            this.update_in(cx, |this, window, cx| {
                this.hover.pending = None;
                this.show_hover(hover(fix), window, cx);
            })
            .ok();
        });
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |_, _, cx| drop(this.update(cx, |this, _| this.hover.pending = None)));
        self.hover.pending = Some(Pending { element: offset..offset, _task: task, _keys: keys });
    }

    /// `closeHint`.
    pub(super) fn close_hover(&mut self, cx: &mut Context<Self>) {
        self.hover.pending = None;
        self.close_popup(cx);
    }

    fn close_popup(&mut self, cx: &mut Context<Self>) {
        if let Some(current) = self.hover.current.take() {
            current.popup.close(cx);
        }
    }

    pub(super) fn shows_hover_popup(&self) -> bool {
        self.hover.current.is_some()
    }

    /// While a popup shows, a press anywhere in the window or a scroll of the view closes it.
    pub(super) fn hover_watch(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        if self.hover.current.as_ref().is_some_and(|current| current.scroll != self.scroll) {
            self.close_hover(cx);
        }
        let this = cx.weak_entity();
        let shown = self.hover.current.is_some() || self.hover.pending.is_some();
        // `closeHintOnMovingMouseAway`: from the stripe, the mouse may go into the popup only.
        let leaves = self.stripe_popup().is_some_and(|popup| !popup.keep).then(|| (self.stripe.read(cx).bounds(), this.clone()));
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if let Some((stripe, this)) = leaves {
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Capture && !stripe.contains(&event.position) {
                            this.update(cx, |this, cx| this.close_hover(cx)).ok();
                        }
                    });
                }
                if shown {
                    window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Capture {
                            this.update(cx, |this, cx| this.close_hover(cx)).ok();
                        }
                    });
                }
            },
        )
        .absolute()
        .size_0()
    }
}
