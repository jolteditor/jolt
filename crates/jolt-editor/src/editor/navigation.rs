// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/CtrlMouseHandler.kt
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/CtrlMouseData.kt
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/actions/GotoDeclarationAction.kt
// - platform/lang-impl/src/com/intellij/ide/actions/GotoRelatedSymbolAction.kt
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/IdeMouseEventDispatcher.java

//! Going from a name to what it stands for: the actions, the link the text under the mouse becomes
//! while the keys of such an action's mouse shortcut are down, and the click.

use std::ops::Range;

use gpui::{Modifiers, ModifiersChangedEvent, MouseUpEvent, Task};
use jolt_ui::popup_menu::ActionClicks;
use jolt_ui::tool_window_balloon::MessageType;

use super::*;
use crate::gutter::GutterArea;

/// The actions that lead somewhere from a place in the text.
pub const NAVIGATION: [&str; 5] = ["GotoDeclaration", "GotoDeclarationOnly", "GotoTypeDeclaration", "GotoImplementation", "GotoRelated"];

/// `GotoRelatedSymbolAction`: how long its balloon shows.
const BALLOON_TIME: Duration = Duration::from_secs(3);

/// The actions that look for the usages of a name.
pub const USAGES: [&str; 3] = ["FindUsages", "ShowUsages", "ShowSettingsAndFindUsages"];

/// Finds what the names in a text stand for.
pub trait NavigationProvider {
    /// The text at `offset` that `action` would lead away from (`getCtrlMouseData`), if it is
    /// known that it leads anywhere. None if there is no one to ask.
    fn link(&self, action: &'static str, offset: usize, cx: &mut App) -> Option<Task<Option<Range<usize>>>>;

    /// Whether it knows what the file declares.
    fn has_structure(&self, _: &App) -> bool {
        false
    }

    /// Where the methods and classes of the file start, in order (`MethodUpDownUtil.getNavigationOffsets`).
    fn declarations(&self, _: &App) -> Option<Task<Vec<usize>>> {
        None
    }

    /// Whether it knows hierarchies of calls, and of types.
    fn hierarchies(&self, _: &App) -> (bool, bool) {
        (false, false)
    }

    /// Performs one of the [`NAVIGATION`] or [`USAGES`] actions at `offset`.
    fn go(&self, action: &'static str, offset: usize, editor: Entity<Editor>, window: &mut Window, cx: &mut App);
}

#[derive(Default)]
pub(super) struct Navigation {
    provider: Option<Rc<dyn NavigationProvider>>,
    link: Option<Link>,
    /// The link being looked for.
    pending: Option<(&'static str, usize, Task<()>)>,
    /// The button pressed over text, and the keys that were down.
    pressed: Option<(Modifiers, MouseButton)>,
    /// The same, wherever that was in the editor.
    pressed_with: Option<(Modifiers, MouseButton)>,
    /// Whether the action performed last was so while a hint showed.
    over_hint: bool,
}

impl Navigation {
    pub(super) fn has_structure(&self, cx: &App) -> bool {
        self.provider.as_ref().is_some_and(|provider| provider.has_structure(cx))
    }

    pub(super) fn declarations(&self, cx: &App) -> Option<Task<Vec<usize>>> {
        self.provider.as_ref()?.declarations(cx)
    }

    pub(super) fn hierarchies(&self, cx: &App) -> (bool, bool) {
        self.provider.as_ref().map(|provider| provider.hierarchies(cx)).unwrap_or_default()
    }
}

/// `CtrlMouseState`.
struct Link {
    action: &'static str,
    range: Range<usize>,
    /// It has a hint.
    has_hint: bool,
}

/// `getCtrlMouseAction`: the one action that a click with these keys performs, if it leads somewhere.
fn action_of(modifiers: Modifiers, button: MouseButton, cx: &App) -> Option<&'static str> {
    if button == MouseButton::Left && !modifiers.modified() {
        return None;
    }
    let clicked = ActionClicks::actions(modifiers, button, 1, cx);
    let mut actions = NAVIGATION.into_iter().filter(|action| clicked.iter().any(|clicked| clicked == action));
    actions.next().filter(|_| actions.next().is_none())
}

impl Editor {
    pub fn set_navigation_provider(&mut self, provider: Option<Rc<dyn NavigationProvider>>) {
        self.navigation = Navigation { provider, ..Navigation::default() };
    }

    /// The text shown as a link.
    pub fn link(&self) -> Option<Range<usize>> {
        self.navigation.link.as_ref().map(|link| link.range.clone())
    }

    pub(super) fn close_link(&mut self, cx: &mut Context<Self>) {
        self.navigation.pending = None;
        if let Some(link) = self.navigation.link.take() {
            if link.has_hint {
                self.hint = None;
            }
            cx.notify();
        }
    }

    /// `highlightAndHint`: shows a link that the mouse is over at `offset`, and what it leads to.
    fn show_link(&mut self, action: &'static str, range: Range<usize>, hint: Option<SharedString>, offset: usize, cx: &mut Context<Self>) {
        self.navigation.pending = None;
        if self.navigation.link.as_ref().is_some_and(|link| link.action == action && link.range == range) {
            return;
        }
        self.close_link(cx);
        let hint = hint.filter(|_| !self.is_hover_shown());
        self.navigation.link = Some(Link { action, range, has_hint: hint.is_some() });
        if let Some(hint) = hint {
            self.show_hint(EditorHint::new(hint, HintPosition::Above), offset, cx);
        }
        cx.notify();
    }

    /// `CtrlMouseHandler2.mouseMoved`.
    pub(super) fn on_link_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.update_hint_link(event.position, event.modifiers, window, cx);
        self.update_hovered_lens(Some(event.position).filter(|_| event.pressed_button.is_none()), cx);
        if event.pressed_button.is_some() {
            return;
        }
        let action = action_of(event.modifiers, MouseButton::Left, cx);
        let Some((action, offset)) = action.zip(self.offset_under(event.position, window, cx)) else { return self.close_link(cx) };
        self.look_for_link(action, offset, cx);
    }

    /// `keyPressed` and `keyReleased`: other keys may make it another action's link.
    pub(super) fn on_link_keys(&mut self, event: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.update_hint_link(window.mouse_position(), event.modifiers, window, cx);
        let Some(link) = &self.navigation.link else { return };
        match action_of(event.modifiers, MouseButton::Left, cx) {
            Some(action) if action == link.action => {}
            Some(action) => {
                let offset = link.range.start;
                self.look_for_link(action, offset, cx);
            }
            None => self.close_link(cx),
        }
    }

    fn look_for_link(&mut self, action: &'static str, offset: usize, cx: &mut Context<Self>) {
        // `LspDefinitionCache`: what was found holds within its range.
        if self.navigation.link.as_ref().is_some_and(|link| link.action == action && link.range.contains(&offset)) {
            self.navigation.pending = None;
            return;
        }
        if self.navigation.pending.as_ref().is_some_and(|(asked, at, _)| (*asked, *at) == (action, offset)) {
            return;
        }
        if let Some((range, hint)) = self.web_target(action, offset, cx) {
            return self.show_link(action, range, Some(hint), offset, cx);
        }
        let asked = self.navigation.provider.clone().and_then(|provider| provider.link(action, offset, cx));
        let Some(asked) = asked else {
            return match self.known_target(action, offset, cx) {
                Some((range, hint)) => self.show_link(action, range, hint, offset, cx),
                None => self.close_link(cx),
            };
        };
        let task = cx.spawn(async move |this, cx| {
            let found = asked.await;
            this.update(cx, |this, cx| {
                let len = this.document.len_chars();
                let found = found.filter(|range| !range.is_empty() && range.end <= len).map(|range| (range, None));
                match found.or_else(|| this.known_target(action, offset, cx)) {
                    Some((range, hint)) => this.show_link(action, range, hint, offset, cx),
                    None => this.close_link(cx),
                }
            })
            .ok();
        });
        self.navigation.pending = Some((action, offset, task));
    }

    pub(super) fn press_link(&mut self, event: &MouseDownEvent, window: &Window, cx: &App) {
        let single = event.click_count == 1 && self.embedded.is_none();
        self.navigation.pressed_with = Some((event.modifiers, event.button));
        self.navigation.pressed =
            (single && self.offset_under(event.position, window, cx).is_some()).then_some((event.modifiers, event.button));
    }

    /// A button released over the line numbers with the keys that Go to Declaration has for clicks: a comparison opens the line in
    /// the file (`OpenInEditorWithMouseAction`), and the editor has nothing more to do with the release.
    pub(super) fn release_over_numbers(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) -> bool {
        let Some((modifiers, button)) = self.navigation.pressed_with.take().filter(|_| self.kind == EditorKind::Diff) else { return false };
        let goes = ActionClicks::actions(modifiers, button, event.click_count as u8, cx).iter().any(|action| action == "GotoDeclaration");
        if !goes || self.gutter_area(event.position, cx) != Some(GutterArea::LineNumbers) {
            return false;
        }
        self.end_drag();
        self.folding.pressed_at = None;
        cx.emit(EditorEvent::LineNumberClicked(self.line_start_at(event.position.y, cx).line));
        cx.notify();
        true
    }

    /// `IdeMouseEventDispatcher.dispatchMouseEvent`: the button's release performs the action of the
    /// keys it was pressed with, unless the mouse was dragged.
    pub(super) fn release_link(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let pressed = self.navigation.pressed.take();
        self.close_link(cx);
        if let Some(action) =
            pressed.filter(|_| self.selection().is_none()).and_then(|(modifiers, button)| action_of(modifiers, button, cx))
        {
            self.go(action, window, cx);
        }
    }

    pub(super) fn go(&mut self, action: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.navigation.over_hint = self.hint.is_some() || self.hint_hidden;
        if links::follows_links(action)
            && let Some(link) = self.web_link_at(self.caret_offset())
        {
            return cx.open_url(&link.address);
        }
        match self.navigation.provider.clone() {
            Some(provider) => {
                let (offset, editor) = (self.caret_offset(), cx.entity());
                // It may open another file in this editor's place.
                window.defer(cx, move |window, cx| provider.go(action, offset, editor, window, cx));
            }
            None => self.nowhere_to_go(action, window, cx),
        }
    }

    /// Whether a hint showed when the action was performed that [`NavigationProvider::go`] is told:
    /// `ShowUsagesAction` invoked again over its hint looks further.
    pub fn performed_over_hint(&self) -> bool {
        self.navigation.over_hint
    }

    pub(super) fn no_declaration(&mut self, cx: &mut Context<Self>) {
        self.information_hint("Cannot find declaration to go to", cx);
    }

    /// What an action that leads nowhere says: `notifyNowhereToGo`, `GotoImplementationHandler.getNotFoundMessage`.
    pub fn nowhere_to_go(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            "GotoDeclaration" | "GotoDeclarationOnly" => {
                if !self.follow_known_link(window, cx) {
                    self.no_declaration(cx);
                }
            }
            // FindBundle `find.no.usages.at.cursor.error`.
            "FindUsages" | "ShowUsages" | "ShowSettingsAndFindUsages" => self.error_hint(
                "Cannot search for usages from this location.\nPlace the caret on the element to find usages for and try again.",
                cx,
            ),
            "GotoImplementation" => self.error_hint("No implementations found", cx),
            "GotoRelated" => {
                // In IntelliJ also a line above the middle of a view that doesn't show the caret.
                let at = point(self.popup_position(cx).x, self.popup_line_top(cx));
                self.balloons.show_message(MessageType::Error, "No related symbols", at, HintPosition::Above, BALLOON_TIME, window, cx);
            }
            _ => {}
        }
    }
}
