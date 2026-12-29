// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/IntentionHintComponent.java
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/IntentionsUIImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/ShowIntentionsPass.java

//! The light bulb at the caret's line when something can be done there.

use std::sync::Arc;

use gpui::AnyElement;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::highlight_hover_popup::SHOW_ACTIONS;
use jolt_ui::popup_menu::ActionShortcuts;

use super::line_ends::first_non_space;
use super::*;
use crate::{ContextAction, Severity};

/// `DaemonCodeAnalyzerSettings.getAutoReparseDelay`, and the hint's own delay.
const ANALYSIS_DELAY: Duration = Duration::from_millis(300);
const DELAY: Duration = Duration::from_millis(500);
/// `LightBulbUtil.NORMAL_BORDER_SIZE`, and the icons' size.
const BORDER: f32 = 6.;
const ICON: f32 = 16.;
const HEIGHT: f32 = BORDER + ICON + BORDER;

/// What the actions were found for.
#[derive(Clone)]
struct Place {
    document: Arc<Document>,
    caret: usize,
    selection: Option<(Position, Position)>,
    diagnostics: Rc<Vec<crate::Diagnostic>>,
    focused: bool,
}

#[derive(Default)]
pub(super) struct LightBulb {
    place: Option<Place>,
    /// What can be done at the place, once it is known (`CachedIntentions`).
    actions: Option<Vec<ContextAction>>,
    /// Where it is in the text while it shows, from the text's start.
    shown: Option<Point<f32>>,
    hovered: bool,
    /// The list of actions shows, or is about to, at a place in the window if a click asked for it.
    list: Option<Option<Point<Pixels>>>,
    /// The caret hasn't moved since Escape (`isEscapeJustPressed`).
    escaped: bool,
    /// Looks for actions.
    task: Option<gpui::Task<()>>,
    /// Shows the bulb after its delay, also if the same actions are found again meanwhile.
    showing: Option<gpui::Task<()>>,
    keys: Option<gpui::Subscription>,
}

impl Editor {
    /// Looks for actions when the caret, the text or its problems have changed (`DaemonListeners`).
    pub(super) fn update_light_bulb(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.viewer || self.kind != EditorKind::MainEditor {
            return;
        }
        if !self.may_have_actions() {
            // The last problem with a fix is gone.
            let bulb = &self.light_bulb;
            if (bulb.actions.is_some() || bulb.task.is_some()) && bulb.list.is_none() {
                self.light_bulb = LightBulb::default();
            }
            return;
        }
        let now = Place {
            document: self.document.clone(),
            caret: self.caret_offset(),
            selection: self.selection(),
            diagnostics: self.diagnostics.clone(),
            focused: self.focus_handle.is_focused(window),
        };
        let same =
            |place: &Place| Arc::ptr_eq(&place.document, &now.document) && (place.caret, place.selection) == (now.caret, now.selection);
        let unmoved = self.light_bulb.place.as_ref().is_some_and(same);
        let known = |place: &Place| Rc::ptr_eq(&place.diagnostics, &now.diagnostics) && (place.focused || !now.focused);
        if unmoved && self.light_bulb.place.as_ref().is_some_and(known) {
            return;
        }
        let focused = now.focused;
        let bulb = &mut self.light_bulb;
        bulb.place = Some(now);
        if !unmoved {
            *bulb = LightBulb { place: bulb.place.take(), ..Default::default() };
        }
        if !focused {
            return;
        }
        let owner = window.window_handle();
        bulb.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ANALYSIS_DELAY).await;
            let Ok(asked) = this.update(cx, |this, cx| this.context_actions(cx)) else { return };
            let actions = match asked {
                Some(asked) => asked.await,
                None => Vec::new(),
            };
            this.update(cx, |this, cx| this.found_actions(actions, owner, cx)).ok();
        }));
    }

    /// Other actions can be done now, though nothing in the text has changed.
    pub(super) fn look_for_actions_again(&mut self) {
        self.light_bulb.place = None;
    }

    /// `IntentionsUIImpl.update`: shows the bulb for `actions`, or leaves it if they are the same.
    fn found_actions(&mut self, actions: Vec<ContextAction>, owner: gpui::AnyWindowHandle, cx: &mut Context<Self>) {
        let same = |known: &Vec<ContextAction>| {
            known.len() == actions.len() && known.iter().zip(&actions).all(|(a, b)| (&a.text, a.fixes) == (&b.text, b.fixes))
        };
        let changed = !self.light_bulb.actions.as_ref().is_some_and(same);
        let empty = actions.is_empty();
        self.light_bulb.actions = Some(actions);
        if !changed || self.light_bulb.list.is_some() {
            return;
        }
        self.light_bulb.showing = None;
        if self.light_bulb.shown.take().is_some() {
            cx.notify();
        }
        let shows = !empty
            && EditorSettings::get(cx).intention_bulb
            && self.hint.is_none()
            && self.secondary.is_empty()
            && !self.fills_in()
            && !self.light_bulb.escaped
            // `LightBulbPanel`: the toolbar has a button for them.
            && !self.can_show_selection_toolbar(cx);
        if shows {
            self.hide_light_bulb_by_keys(owner, cx);
            self.light_bulb.showing = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DELAY).await;
                this.update(cx, |this, cx| {
                    this.light_bulb.shown = this.light_bulb_place(cx);
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// `HIDE_BY_ANY_KEY`.
    fn hide_light_bulb_by_keys(&mut self, owner: gpui::AnyWindowHandle, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        self.light_bulb.keys = Some(cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != owner {
                return;
            }
            let escaped = event.keystroke.key == "escape";
            this.update(cx, |this, cx| {
                let bulb = &mut this.light_bulb;
                if bulb.list.is_none() {
                    (bulb.shown, bulb.task, bulb.showing, bulb.hovered) = (None, None, None, false);
                    bulb.escaped |= escaped;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// `LightBulbUtil.getPositionMultiLine`: in the caret's line if there is room before its text,
    /// else over it, or under it at the top.
    fn light_bulb_place(&self, cx: &App) -> Option<Point<f32>> {
        let line_height = f32::from(self.metrics(cx).line_height_px());
        let projection = self.projection(cx);
        let document = projection.as_ref().map_or(&self.document, |projection| &projection.doc);
        let line = self.shown_caret(projection.as_deref()).line;
        let text_x = first_non_space(document, line).map(|column| {
            let columns = document.visual_column(line, column);
            columns as f32 * self.metrics(cx).space_width
        });
        let view = f32::from(self.painted.get().size.height);
        let y = bulb_y(line as f32 * line_height, line_height, self.scroll.map(f32::from), view, text_x)?;
        Some(point(f32::from(self.scroll.x), y))
    }

    /// What can be done at the caret, if that is already known.
    pub fn known_actions(&self) -> Option<Vec<ContextAction>> {
        let place = self.light_bulb.place.as_ref()?;
        let same = Arc::ptr_eq(&place.document, &self.document)
            && (place.caret, place.selection) == (self.caret_offset(), self.selection())
            && Rc::ptr_eq(&place.diagnostics, &self.diagnostics);
        self.light_bulb.actions.clone().filter(|_| same)
    }

    /// The list of `actions` opens: the bulb shows with it. Says where in the window the list goes
    /// if a click on the bulb asked for it.
    pub fn list_actions(&mut self, actions: &[ContextAction], cx: &mut Context<Self>) -> Option<Point<Pixels>> {
        let place = self.light_bulb.list.take().flatten();
        self.light_bulb.actions = Some(actions.to_vec());
        self.light_bulb.list = Some(place);
        (self.light_bulb.task, self.light_bulb.showing) = (None, None);
        if self.light_bulb.shown.is_none() && EditorSettings::get(cx).intention_bulb && !self.viewer && !self.can_show_selection_toolbar(cx)
        {
            self.light_bulb.shown = self.light_bulb_place(cx);
        }
        cx.notify();
        place
    }

    /// The list closed, and the bulb with it (`IntentionPopup.cancelled`).
    pub fn actions_closed(&mut self, cx: &mut Context<Self>) {
        let bulb = &mut self.light_bulb;
        (bulb.shown, bulb.list, bulb.hovered) = (None, None, false);
        cx.notify();
    }

    /// `findPositionForBulbButton`: at the bulb's bottom left, and under the caret's line.
    fn press_light_bulb(&mut self, origin: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut at = origin + point(px(1.), px(HEIGHT));
        if at.y <= self.popup_line_top(cx) {
            at.y += px(1.) + self.metrics(cx).line_height_px();
        }
        self.light_bulb.list = Some(Some(at));
        window.focus(&self.focus_handle, cx);
        window.dispatch_action(Box::new(PerformAction { id: SHOW_ACTIONS.into() }), cx);
    }

    /// `LightBulbPanel`: the bulb, and with the mouse on it an arrow and a border.
    pub(super) fn render_light_bulb(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.light_bulb.shown?;
        let bounds = self.painted.get();
        let place = at - self.scroll.map(f32::from);
        // `HIDE_IF_OUT_OF_EDITOR`.
        if place.y < 0. || place.y > f32::from(bounds.size.height) {
            return None;
        }
        let place = point(px(self.gutter(cx).width + place.x), px(place.y));
        let error = self.light_bulb.actions.iter().flatten().any(|action| action.fixes == Some(Severity::Error));
        let bulb = if error { "expui/codeInsight/quickfixBulb.svg" } else { "expui/codeInsight/intentionBulb.svg" };
        let active = self.light_bulb.hovered;
        let border = cx.theme().scheme_color("SELECTED_TEARLINE_COLOR").unwrap_or(gpui::rgb(0x9C9C9C).into());
        let origin = bounds.origin + place;
        let label = div()
            .id("light-bulb")
            .absolute()
            .left(px(BORDER - 1.))
            .top(px(BORDER - 1.))
            .w(px(2. * ICON))
            .h(px(ICON))
            .flex()
            .occlude()
            .cursor(gpui::CursorStyle::Arrow)
            .child(jolt_ui::icon(bulb).size(px(ICON)))
            .when(active, |label| label.child(jolt_ui::icon("expui/general/chevronDown.svg").size(px(ICON))))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.light_bulb.hovered = *hovered || this.light_bulb.list.is_some();
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.press_light_bulb(origin, window, cx);
                }),
            );
        let help = ActionShortcuts::text(SHOW_ACTIONS, cx).map(|_| {
            let area = div().id("light-bulb-help").absolute().size_full();
            HelpTooltip::for_action(SHOW_ACTIONS, None, cx).install_on(area, "light-bulb-help", window, cx)
        });
        let panel = div()
            .absolute()
            .left(place.x)
            .top(place.y)
            .w(px(2. * (BORDER + ICON)))
            .h(px(HEIGHT))
            .border_1()
            .border_color(if active { border } else { gpui::transparent_black() })
            .child(label.children(help));
        Some(panel.into_any_element())
    }
}

/// The panel's top for a line at `line_y` whose text starts at `text_x`; none out of sight or
/// where it wouldn't fit under the line.
fn bulb_y(line_y: f32, line_height: f32, scroll: Point<f32>, view: f32, text_x: Option<f32>) -> Option<f32> {
    if line_y < scroll.y || line_y + HEIGHT >= scroll.y + view {
        return None;
    }
    let fits = text_x.is_some_and(|x| x > scroll.x + HEIGHT);
    Some(if line_height >= ICON && fits {
        line_y + ((line_height - HEIGHT) / 2.).trunc()
    } else if line_y - HEIGHT >= scroll.y {
        line_y - HEIGHT
    } else {
        line_y + line_height
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bulb_keeps_off_the_carets_line() {
        let y = |line: f32, scroll: f32, text_x| bulb_y(line * 22., 22., point(0., scroll), 220., text_x);
        assert_eq!(y(4., 0., Some(31.2)), Some(85.));
        assert_eq!(y(4., 0., Some(0.)), Some(60.));
        assert_eq!(y(4., 0., None), Some(60.));
        assert_eq!(y(1., 0., Some(0.)), Some(44.));
        assert_eq!(y(9., 0., Some(0.)), None);
        assert_eq!(y(4., 100., Some(0.)), None);
    }
}
