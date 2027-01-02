// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/FloatingToolbar.kt
// - platform/platform-impl/src/com/intellij/ui/codeFloatingToolbar/CodeFloatingToolbar.kt
// - platform/platform-impl/src/com/intellij/ui/codeFloatingToolbar/FloatingToolbarCustomizer.kt
// - platform/platform-impl/src/com/intellij/ui/codeFloatingToolbar/RefactorDropdownActionGroup.kt
// - platform/platform-impl/src/com/intellij/codeInsight/hint/HintManagerImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/generation/actions/SurroundWithActionBase.kt

//! The toolbar over text selected with the mouse: what can be done with the text, as buttons and menus. Markdown files have one of
//! their own (`markdown_toolbar`), a plain `FloatingToolbar` where the others' is `CodeFloatingToolbar`.

use std::ops::Range;
use std::time::Duration;

use jolt_ui::advanced_settings::{HIDE_MARKDOWN_TOOLBAR, HIDE_SELECTION_TOOLBAR};
use jolt_ui::hint_toolbar::{HintButton, HintToolbar};
use jolt_ui::list_popup;
use jolt_ui::popup_menu::{ActionAvailability, ActionGroups, ActionKeystrokes, ActionState, ActionTexts, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::popup_window;

use super::*;
use crate::surrounding::{Surrounding, surroundings};

/// How long the last wish to show or hide it waits for another one (`hintRequests.debounce`).
const REQUEST_DELAY: Duration = Duration::from_millis(50);
/// `HintManagerImpl`'s, after the editor has lost the focus.
const FOCUS_LOST_DELAY: Duration = Duration::from_millis(200);
/// The registry's `floating.codeToolbar.verticalOffset`.
const VERTICAL_OFFSET: f32 = 2.;

/// `ActionPlaces.EDITOR_FLOATING_TOOLBAR`.
pub const PLACE: &str = "EditorFloatingToolbar";
pub const GROUP: &str = "Floating.CodeToolbar";
const EXTRACT: &str = "Floating.CodeToolbar.Extract";
const SURROUND: &str = "Floating.CodeToolbar.Surround";
pub const SHOW_ACTIONS: &str = "ShowIntentionActions";
const COMMENT: &str = "CommentByLineComment";
const REFORMAT: &str = "ReformatCode";
/// `MoreActionGroup`, and what is in it (`createConfigureGroup`).
const MORE: &str = "MoreActionGroup";
/// Opens the dialog that changes what is in the toolbar. Whoever keeps the changes performs it.
pub const CUSTOMIZE: &str = "Floating.CodeToolbar.Customize";
/// `ActionButton.getFallbackIcon`.
const UNKNOWN_ICON: &str = "expui/toolbar/unknown.svg";
/// Turns the toolbar off for good (`DisableCodeFloatingToolbarAction`). Whoever keeps the settings performs it.
pub const DISABLE: &str = "Floating.CodeToolbar.Disable";

/// What needs a debugger's session (`XDebugger.Code.Toolbar`).
const DEBUGGING: [&str; 2] = ["EvaluateExpression", "Debugger.AddToWatch"];

/// The languages without anything to extract (`FloatingToolbarLanguageBean.isMinimal`), and those without the toolbar.
const MINIMAL: &[&str] = &["bash", "css", "html", "json", "toml", "xml", "yaml"];
const WITHOUT: &[&str] = &["text"];

#[derive(Default)]
pub(super) struct SelectionToolbar {
    shown: Option<Shown>,
    /// Shows or hides it in a moment.
    request: Option<gpui::Task<()>>,
    /// It has shown for this selection, or shouldn't: the mouse has to leave the selection first (`preventHintFromShowing`).
    prevented: bool,
    /// The text and the selection last time, to notice their changes.
    seen: Option<(Arc<Document>, CaretState)>,
    /// What was selected as the mouse or a key was let go last (`lastSelection`).
    last: Option<(Arc<Document>, Range<usize>)>,
    /// It gave way to another popup, and whether it showed (`hideWhilePopupVisible`).
    gave_way: Option<bool>,
}

struct Shown {
    toolbar: Entity<HintToolbar>,
    /// The one with the kinds of lists, under Markdown's.
    lists: Option<Entity<HintToolbar>>,
    /// How far the view was scrolled as it was placed last.
    scroll: Point<Pixels>,
    _closing: Vec<gpui::Subscription>,
}

impl Shown {
    fn close(self, cx: &mut App) {
        for toolbar in self.lists.into_iter().chain([self.toolbar]) {
            toolbar.update(cx, |toolbar, cx| toolbar.close(cx));
        }
    }
}

/// What `updateOnProbablyChangedSelection` finds.
#[derive(Debug, PartialEq)]
enum Selected {
    Nothing,
    Same,
    Other,
}

impl Editor {
    /// The toolbar, while it shows.
    pub fn selection_toolbar(&self) -> Option<&Entity<HintToolbar>> {
        self.selection_toolbar.shown.as_ref().map(|shown| &shown.toolbar)
    }

    pub(super) fn plugin_toolbar(&self) -> Option<(&'static str, &'static str)> {
        jolt_plugin_catalog::selection_toolbar(self.document.syntax()?.language().name)
    }

    /// Whether the file's editor has it (`FloatingCodeToolbarEditorCustomizer`).
    fn has_selection_toolbar(&self) -> bool {
        let language = self.document.syntax().map(|syntax| syntax.language().name);
        self.kind == EditorKind::MainEditor
            && !self.one_line
            && self.embedded.is_none()
            && !self.renderer_mode
            && language.is_some_and(|name| !WITHOUT.contains(&name) || self.plugin_toolbar().is_some())
    }

    /// `isEnabled`.
    fn is_selection_toolbar_enabled(&self) -> bool {
        if self.is_markdown() {
            return !HIDE_MARKDOWN_TOOLBAR.is_on() && !self.viewer;
        }
        !HIDE_SELECTION_TOOLBAR.is_on() && !self.viewer && !self.is_write_protected() && self.selection_toolbar.gave_way.is_none()
    }

    /// `canBeShownAtCurrentSelection`.
    pub(super) fn can_show_selection_toolbar(&self) -> bool {
        self.has_selection_toolbar()
            && self.is_selection_toolbar_enabled()
            && self.has_selection()
            && (if self.is_markdown() { !self.is_selection_of_code() } else { !self.fills_in() })
    }

    /// Whether the toolbar for what is selected has the button for the context actions. Markdown's has none.
    pub(super) fn has_toolbar_for_actions(&self) -> bool {
        self.plugin_toolbar().is_none() && self.can_show_selection_toolbar()
    }

    /// `scheduleShow` and `scheduleHide`.
    fn request_selection_toolbar(&mut self, shows: bool, window: &mut Window, cx: &mut Context<Self>) {
        if shows && (self.selection_toolbar.prevented || !self.is_selection_toolbar_enabled()) {
            return;
        }
        self.selection_toolbar.request = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(REQUEST_DELAY).await;
            this.update_in(cx, |this, window, cx| match shows {
                true => this.show_selection_toolbar(window, cx),
                false => _ = this.hide_selection_toolbar(cx),
            })
            .ok();
        }));
    }

    /// `EditorSelectionListener` and `DocumentChangeListener`: a changed selection may show it again, unless a double click has
    /// changed it, and a changed text hides it.
    pub(super) fn watch_selection(&mut self, is_double_click: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_selection_toolbar() {
            return;
        }
        self.settle_selection_toolbar();
        let now = (self.document.clone(), self.own_caret());
        let Some((document, caret)) = self.selection_toolbar.seen.replace(now.clone()) else { return };
        if !Arc::ptr_eq(&document, &now.0) && !document.rope().is_instance(now.0.rope()) {
            self.selection_toolbar.prevented = false;
            // `shouldSurviveDocumentChange`.
            if self.plugin_toolbar().is_none() && (self.selection_toolbar.shown.is_some() || self.selection_toolbar.request.is_some()) {
                self.request_selection_toolbar(false, window, cx);
            }
        }
        if let Some((plugin, group)) = self.plugin_toolbar()
            && (caret != now.1 || !document.rope().is_instance(now.0.rope()))
        {
            self.update_plugin_toolbars(plugin, group, window, cx);
        }
        if (caret.selects() || now.1.selects()) && caret.selection() != now.1.selection() {
            // `disableForDoubleClickSelection`.
            self.selection_toolbar.prevented = is_double_click && !self.is_markdown();
        }
        // `DisableCodeFloatingToolbarAction`.
        if self.selection_toolbar.shown.is_some() && HIDE_SELECTION_TOOLBAR.is_on() && !self.is_markdown() {
            self.request_selection_toolbar(false, window, cx);
        }
    }

    /// `updateOnProbablyChangedSelection`.
    fn look_at_selection(&mut self) -> Selected {
        let (start, end) = self.selected_chars();
        let now = (start != end).then(|| (self.document.clone(), start..end));
        let last = std::mem::replace(&mut self.selection_toolbar.last, now.clone());
        let Some((document, range)) = now else { return Selected::Nothing };
        let same = last.is_some_and(|(before, selected)| before.rope().slice(selected) == document.rope().slice(range));
        if same { Selected::Same } else { Selected::Other }
    }

    /// `MouseListener.mouseReleased`.
    pub(super) fn release_selection(&mut self, click_count: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_selection_toolbar() {
            return;
        }
        self.watch_selection(click_count == 2, window, cx);
        match self.look_at_selection() {
            Selected::Nothing => self.request_selection_toolbar(false, window, cx),
            Selected::Same => {}
            Selected::Other if self.selection_toolbar.shown.is_some() => self.place_selection_toolbar(window, cx),
            Selected::Other => self.request_selection_toolbar(true, window, cx),
        }
    }

    /// `KeyboardListener.keyReleased`.
    pub(super) fn key_released_over_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_selection_toolbar() && self.look_at_selection() != Selected::Same {
            self.request_selection_toolbar(false, window, cx);
        }
    }

    /// `MouseMotionListener.mouseMoved`.
    pub(super) fn move_over_selection(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button.is_some() || !self.has_selection_toolbar() {
            return;
        }
        self.settle_selection_toolbar();
        let spans: Vec<_> = self.carets().into_iter().filter_map(CaretState::span).collect();
        let is_inside = !spans.is_empty() && {
            let place = self.place_in_text(self.place_under(event.position, window, cx));
            spans.iter().any(|(start, end)| *start < place && place < *end)
        };
        if is_inside {
            if self.selection_toolbar.shown.is_none() {
                self.request_selection_toolbar(true, window, cx);
            }
        } else if self.selection_toolbar.shown.is_none() {
            self.selection_toolbar.prevented = false;
        }
    }

    /// `showIfHidden`.
    fn show_selection_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selection_toolbar.prevented = true;
        if self.selection_toolbar.shown.is_some() || !self.can_show_selection_toolbar() {
            return;
        }
        let contribution = self.plugin_toolbar();
        let buttons = match contribution {
            Some((plugin, group)) => self.plugin_buttons(plugin, group, cx),
            None => self.selection_toolbar_buttons(cx),
        };
        if buttons.is_empty() {
            return;
        }
        let frame = window.bounds().origin;
        let editor = cx.weak_entity();
        let place = self.selection_toolbar_place(window, cx);
        let press = move |toolbar: &Entity<HintToolbar>, id: SharedString, window: &mut Window, cx: &mut App| {
            editor.update(cx, |this, cx| this.press_selection_toolbar(toolbar, id, window, cx)).ok();
        };
        let toolbar = HintToolbar::open(buttons, PLACE, |size| frame + place(size.height), press, window, cx);
        if contribution.is_some() {
            toolbar.update(cx, |toolbar, _| toolbar.open_menus_by_click());
        }
        let blur = cx.on_blur(&self.focus_handle.clone(), window, |_, window, cx| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(FOCUS_LOST_DELAY).await;
                this.update_in(cx, |this, window, cx| {
                    // `isChildPopupFocused`.
                    let stays = popup_window::owns_popup(window.window_handle().window_id()) || window.is_window_active();
                    if !stays || !this.focus_handle.is_focused(window) {
                        this.hide_selection_toolbar(cx);
                    }
                })
                .ok();
            })
            .detach();
        });
        let release = cx.on_release(|this, cx| {
            if let Some(shown) = this.selection_toolbar.shown.take() {
                shown.close(cx);
            }
        });
        self.selection_toolbar.shown = Some(Shown { toolbar, lists: None, scroll: self.scroll, _closing: vec![blur, release] });
        cx.notify();
    }

    /// Shows it if it can be shown for what is selected, for the list of what can be done to go under it
    /// (`IntentionHintComponent.showPopupFromToolbar`).
    pub fn selection_toolbar_for_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<HintToolbar>> {
        if self.has_toolbar_for_actions() {
            self.selection_toolbar.request = None;
            self.show_selection_toolbar(window, cx);
        }
        self.selection_toolbar().cloned()
    }

    /// While it shows, a press anywhere in the window hides it (`setCancelOnClickOutside`).
    pub(super) fn selection_toolbar_watch(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.selection_toolbar.shown.as_ref()?;
        let this = cx.weak_entity();
        let listen = move |_: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    this.update(cx, |this, cx| _ = this.hide_selection_toolbar(cx)).ok();
                }
            });
        };
        Some(gpui::canvas(|_, _, _| {}, listen).absolute().size_0())
    }

    /// Hides it; whether it showed.
    pub(super) fn hide_selection_toolbar(&mut self, cx: &mut Context<Self>) -> bool {
        self.selection_toolbar.request = None;
        let Some(shown) = self.selection_toolbar.shown.take() else { return false };
        shown.close(cx);
        cx.notify();
        true
    }

    /// Escape hides the kinds of lists first; whether anything showed.
    pub(super) fn escape_selection_toolbar(&mut self, cx: &mut Context<Self>) -> bool {
        if self.selection_toolbar.shown.as_ref().is_some_and(|shown| shown.lists.is_some()) {
            self.set_kinds_of_lists(None, cx);
            return true;
        }
        self.hide_selection_toolbar(cx)
    }

    /// The toolbar with the kinds of lists, while it shows.
    pub fn kinds_of_lists(&self) -> Option<&Entity<HintToolbar>> {
        self.selection_toolbar.shown.as_ref()?.lists.as_ref()
    }

    pub(super) fn set_kinds_of_lists(&mut self, lists: Option<Entity<HintToolbar>>, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.selection_toolbar.shown else { return };
        if let Some(before) = std::mem::replace(&mut shown.lists, lists) {
            before.update(cx, |before, cx| before.close(cx));
        }
        cx.notify();
    }

    /// The buttons as they are for the text now.
    fn update_plugin_toolbars(&mut self, plugin: &'static str, group: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.selection_toolbar.shown else { return };
        let (toolbar, lists) = (shown.toolbar.clone(), shown.lists.clone());
        let buttons = self.plugin_buttons(plugin, group, cx);
        toolbar.update(cx, |toolbar, cx| toolbar.set_buttons(buttons, window, cx));
        if let Some(lists) = lists {
            let buttons = self.list_buttons(cx);
            lists.update(cx, |lists, cx| lists.set_buttons(buttons, window, cx));
        }
    }

    /// `hideOnPopupConflict`: it gives way to a popup over it, for as long as that shows.
    pub(super) fn give_way_to(&mut self, popup: Bounds<Pixels>, cx: &mut Context<Self>) {
        if self.is_markdown() {
            return;
        }
        let Some(shown) = &self.selection_toolbar.shown else { return };
        if shown.toolbar.read(cx).bounds().intersects(&popup) {
            self.selection_toolbar.gave_way = Some(true);
            self.hide_selection_toolbar(cx);
        }
    }

    /// The popup that it gave way to is gone (`allowInstantShowing`).
    fn settle_selection_toolbar(&mut self) {
        if !self.shows_hover_popup() && self.selection_toolbar.gave_way.take() == Some(true) {
            self.selection_toolbar.prevented = false;
        }
    }

    /// `getHintPosition`: where it goes in the window, by its height.
    fn selection_toolbar_place(&self, window: &Window, cx: &App) -> Box<dyn Fn(f32) -> Point<Pixels>> {
        if self.plugin_toolbar().is_some() {
            Box::new(self.plugin_toolbar_place(cx))
        } else {
            Box::new(self.code_toolbar_place(window, cx))
        }
    }

    fn code_toolbar_place(&self, window: &Window, cx: &App) -> impl Fn(f32) -> Point<Pixels> + use<> {
        let bounds = self.painted.get();
        let line_height = self.metrics(cx).line_height_px();
        let view = self.projection(cx);
        let visual = |offset: usize| {
            let position = self.position_of(offset);
            view.as_ref().map_or(position, |view| view.visual(position))
        };
        // `offsetToXY`, from the view's corner.
        let place = |offset: usize| {
            let shown = visual(offset);
            let x = self.text_x(cx) + px(self.x_of_shown(shown, cx).trunc()) - self.scroll.x;
            point(x, line_height * shown.line as f32 - self.scroll.y)
        };
        let area = Bounds::new(
            point(self.content_left(cx), px(0.)),
            gpui::size(bounds.size.width - px(self.gutter(cx).width), bounds.size.height),
        );
        let (start, end) = self.selected_chars();
        // `shouldBeUnderSelection`, with the registry's `floating.codeToolbar.showBelow`.
        let is_below = area.contains(&place(end));
        // `calculateVisibleRange`.
        let at = |corner: Point<Pixels>| self.place_in_text(self.place_under(bounds.origin + corner, window, cx));
        let sticky = point(px(0.), px(self.sticky_lines_height(cx) as f32));
        let first = self.char_index(at(area.origin + sticky));
        let after = at(area.bottom_right()).line + 1;
        let after = if after < self.document.line_count() { self.char_index(Position { line: after, column: 0 }) } else { usize::MAX };
        let is_out = |offset: usize| !(first..after).contains(&offset);
        // `getLineByVisualStart`, `getOffsetForLine`.
        let line_text = |offset: usize, skips_start: bool| {
            let shown = visual(offset);
            let row = if skips_start && shown.column == 0 { shown.line.saturating_sub(1) } else { shown.line };
            let row = Position { line: row, column: 0 };
            let line = view.as_ref().map_or(row, |view| view.logical(row)).line;
            let text = self.document.line(line).chars().position(|ch| !ch.is_whitespace());
            self.char_index(Position { line, column: text.unwrap_or(0) })
        };
        let offset = if self.position_of(start).line == self.position_of(end).line {
            start
        } else if is_out(start) && is_out(end) {
            line_text(self.caret_offset(), true)
        } else if is_below {
            line_text(end, true)
        } else {
            line_text(start, false)
        };
        let at = bounds.origin + place(offset);
        move |height| {
            let shift = if is_below { line_height + px(VERTICAL_OFFSET) } else { -px(height + VERTICAL_OFFSET) };
            at + point(px(0.), shift)
        }
    }

    /// `updateLocationIfShown`.
    fn place_selection_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.selection_toolbar.shown else { return };
        shown.scroll = self.scroll;
        let toolbar = shown.toolbar.clone();
        let origin = window.bounds().origin + self.selection_toolbar_place(window, cx)(toolbar.read(cx).content_size(cx).height);
        toolbar.update(cx, |toolbar, cx| toolbar.move_to(origin, window, cx));
    }

    /// `updateScrollableHintPosition`: it moves with the text, and goes once it has left the view.
    pub(super) fn follow_scroll_with_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scroll = self.scroll;
        let Some(shown) = self.selection_toolbar.shown.as_mut().filter(|shown| shown.scroll != scroll) else { return };
        let moved = shown.scroll - scroll;
        shown.scroll = scroll;
        let toolbar = shown.toolbar.clone();
        let bounds = toolbar.read(cx).bounds() + moved;
        let origin = toolbar.read(cx).origin(cx) + moved;
        let mut view = self.painted.get();
        view.origin += window.bounds().origin + point(self.content_left(cx), px(0.));
        view.size.width -= px(self.gutter(cx).width);
        if view.intersects(&bounds.dilate(px(1.))) {
            toolbar.update(cx, |toolbar, cx| toolbar.move_to(origin, window, cx));
        } else {
            self.hide_selection_toolbar(cx);
        }
    }

    /// `createActionGroup`: what can be done, what the language has, and More.
    fn selection_toolbar_buttons(&self, cx: &App) -> Vec<HintButton> {
        let minimal = self.document.syntax().is_some_and(|syntax| MINIMAL.contains(&syntax.language().name));
        let text = |id: &str| ActionTexts::text(id, Some(PLACE), cx).unwrap_or_default();
        let actions = HintButton::new(SHOW_ACTIONS, text(SHOW_ACTIONS)).icon("expui/codeInsight/intentionBulb.svg").menu();
        let mut buttons = vec![actions];
        let mut separated = false;
        for entry in ActionGroups::entries_at(GROUP, PLACE, cx) {
            let MenuEntry::Item(mut item) = entry else {
                separated = true;
                continue;
            };
            // `RefactorDropdownActionGroup.update`.
            if item.id == EXTRACT && minimal {
                continue;
            }
            let Some(state) = self.toolbar_action_state(&item, cx) else { continue };
            // A group has its text without an icon, an action the one for unknown ones.
            if item.submenu.is_none() && matches!(item.icon, MenuIcon::None) {
                item.icon = MenuIcon::Path(UNKNOWN_ICON.into());
            }
            let mut button = HintButton::new(item.id.clone(), item.text.clone()).enabled(state.enabled).selected(state.selected);
            button.separated = std::mem::take(&mut separated) && buttons.len() > 1;
            if item.submenu.is_some() {
                button = button.menu();
            }
            button.icon = match item.icon {
                MenuIcon::Path(path) => Some(path),
                _ => None,
            };
            buttons.push(button);
        }
        let more = ActionTexts::message("messages.ActionsBundle", "group.MoreActionGroup.text", &[], cx);
        let more = more.unwrap_or_else(|| "More".into());
        buttons.push(HintButton::new(MORE, more).icon("expui/general/moreVertical.svg").menu());
        buttons
    }

    /// Whether an action of the toolbar can be performed now; none for one it doesn't show.
    fn toolbar_action_state(&self, item: &MenuItem, cx: &App) -> Option<ActionState> {
        let enabled = match item.id.as_ref() {
            COMMENT => crate::comments::available(&self.document).0,
            REFORMAT => self.refactorings(cx).enabled(&item.id) == Some(true),
            EXTRACT | SURROUND => true,
            // Those of a debugger, without a session.
            id if DEBUGGING.contains(&id) => return None,
            // Another one that the user has added.
            _ if item.submenu.is_some() => true,
            id => match self.refactorings(cx).enabled(id) {
                Some(enabled) => enabled,
                None => return Some(ActionAvailability::in_toolbar(id, &item.text, cx)),
            },
        };
        Some(ActionState { enabled, selected: false })
    }

    /// What a menu's button opens, or none for the list of what can be done, which others show.
    fn selection_toolbar_menu(&self, id: &str, cx: &App) -> Vec<MenuEntry> {
        let item = |id: &'static str, fallback: &'static str| {
            let mut item = MenuItem::new(id, ActionTexts::text(id, Some(PLACE), cx).unwrap_or_else(|| fallback.into()));
            item.set_enabled(true);
            item
        };
        if id == MORE {
            let text = ActionTexts::message("messages.ActionsBundle", "action.Floating.CodeToolbar.Customize.text", &[], cx);
            let customize = item(CUSTOMIZE, "Customize Toolbar\u{2026}");
            let customize = MenuItem { text: text.map_or(customize.text.clone(), Into::into), ..customize };
            return vec![MenuEntry::Item(customize), MenuEntry::Item(item(DISABLE, "Don't Show Toolbar"))];
        }
        let groups = ActionGroups::entries_at(GROUP, PLACE, cx);
        let mut children = groups.into_iter().find_map(|entry| match entry {
            MenuEntry::Item(item) if item.id == id => item.submenu,
            _ => None,
        });
        let around = if id == SURROUND { self.surroundings_of_selection() } else { Vec::new() };
        let refactorings = self.refactorings(cx);
        if id != EXTRACT && id != SURROUND {
            children.iter_mut().for_each(|entries| self.present_added(entries, cx));
            return children.unwrap_or_default();
        }
        for entry in children.iter_mut().flatten() {
            if let MenuEntry::Item(item) = entry {
                let enabled = refactorings.enabled(&item.id) == Some(true) || around.iter().any(|with| with.name == &*item.text);
                item.set_enabled(enabled);
                if id == EXTRACT {
                    item.text = super::renaming::refactoring_in_menu(&item.text).to_owned().into();
                }
            }
        }
        children.unwrap_or_default()
    }

    /// The entries of a group that the user has added.
    fn present_added(&self, entries: &mut [MenuEntry], cx: &App) {
        for entry in entries {
            let MenuEntry::Item(item) = entry else { continue };
            let state = self.toolbar_action_state(item, cx).unwrap_or_default();
            match &mut item.submenu {
                Some(entries) => self.present_added(entries, cx),
                None => item.unported = !state.enabled && item.unported,
            }
            item.enabled = state.enabled;
        }
    }

    fn surroundings_of_selection(&self) -> Vec<Surrounding> {
        let (start, end) = self.selected_chars();
        if self.can_surround() && start != end { surroundings(&self.document, start..end, true) } else { Vec::new() }
    }

    /// A button was pressed, or the mouse has rested on one with a menu.
    fn press_selection_toolbar(&mut self, toolbar: &Entity<HintToolbar>, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if self.plugin_toolbar().is_some() {
            // A press outside the kinds of lists closes them.
            self.set_kinds_of_lists(None, cx);
            return self.press_plugin_toolbar(toolbar, id, window, cx);
        }
        let entries = self.selection_toolbar_menu(&id, cx);
        if entries.is_empty() {
            return self.perform_from_toolbar(&id, window, cx);
        }
        let (editor, copied) = (cx.weak_entity(), cx.weak_entity());
        let keys = move |keystroke: &gpui::Keystroke, cx: &mut App| Self::copies_from_toolbar(&copied, keystroke, cx);
        let menu = HintToolbar::menu(toolbar, list_popup::from_menu(entries), keys, cx);
        let perform = move |id: SharedString, window: &mut Window, cx: &mut App| {
            editor.update(cx, |this, cx| this.perform_from_toolbar(&id, window, cx)).ok();
        };
        HintToolbar::show_menu(toolbar, id, menu, perform, |_| {}, window, cx);
    }

    /// `overrideCopyAction`: copies the selected text if the key pressed in a menu is Copy's.
    pub fn copies_from_toolbar(editor: &gpui::WeakEntity<Self>, keystroke: &gpui::Keystroke, cx: &mut App) -> bool {
        if !ActionKeystrokes::matches("$Copy", keystroke, cx) {
            return false;
        }
        let text = editor.read_with(cx, |this, _| this.selected_text()).ok().flatten();
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            jolt_ui::clipboard::write(text, cx);
        }
        true
    }

    fn perform_from_toolbar(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = ActionTexts::text(id, Some(PLACE), cx);
        let around = self.surroundings_of_selection().into_iter().find(|with| name.as_deref() == Some(with.name));
        if let Some(with) = around.filter(|_| id.starts_with("Floating.CodeToolbar.SurroundWith")) {
            return self.change_with_access(move |this, _, cx| this.surround(&with, cx), window, cx);
        }
        window.focus(&self.focus_handle, cx);
        window.dispatch_action(Box::new(PerformAction { id: id.to_owned().into() }), cx);
    }
}

#[cfg(test)]
mod tests {
    use jolt_util::machine_path::MachinePath;

    use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle};

    use super::*;

    const TEXT: &str = "fn one() {\n    let words = 1;\n    let more = words;\n}\n";

    struct Tried {
        window: WindowHandle<Editor>,
        cx: VisualTestContext,
    }

    impl Tried {
        fn new(name: &str, text: &str, cx: &mut TestAppContext) -> Self {
            cx.update(|cx| {
                jolt_ui::init("Islands Dark", cx).expect("the theme");
                cx.set_global(ActionGroups(Rc::new(|_, _| {
                    let mut extract = MenuItem::new(EXTRACT, "Extract");
                    extract.submenu = Some(vec![MenuEntry::Item(MenuItem::new("ExtractMethod", "Extract Method\u{2026}"))]);
                    let mut surround = MenuItem::new(SURROUND, "Surround");
                    surround.submenu = Some(Vec::new());
                    let others = [COMMENT, "EvaluateExpression"].map(|id| MenuItem::new(id, id));
                    [extract, surround].into_iter().chain(others).map(MenuEntry::Item).collect()
                })));
            });
            let crate::document::Opened::Text(document) = crate::document::opened(text.as_bytes(), MachinePath::new(name)) else {
                panic!("the text")
            };
            let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
            let mut cx = VisualTestContext::from_window(window.into(), cx);
            window.update(&mut cx, |editor, window, cx| window.focus(&editor.focus_handle(cx), cx)).expect("the window");
            cx.run_until_parked_with_frame();
            Self { window, cx }
        }

        fn with<R>(&mut self, act: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) -> R) -> R {
            self.window.update(&mut self.cx, act).expect("the window")
        }

        fn at(&mut self, line: usize, column: usize) -> Point<Pixels> {
            self.with(|editor, _, cx| {
                let line_height = editor.metrics(cx).line_height_px();
                let x = editor.text_x(cx) + px(editor.x_of_shown(Position { line, column }, cx) + 1.) - editor.scroll.x;
                editor.painted.get().origin + point(x, line_height * (line as f32 + 0.5) - editor.scroll.y)
            })
        }

        fn drag(&mut self, from: (usize, usize), to: (usize, usize)) {
            let (from, to) = (self.at(from.0, from.1), self.at(to.0, to.1));
            self.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
            self.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            self.cx.run_until_parked_with_frame();
            assert!(!self.shows());
            self.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
            self.wait(60);
        }

        fn wait(&mut self, milliseconds: u64) {
            self.cx.run_until_parked_with_frame();
            self.cx.advance_clock(Duration::from_millis(milliseconds));
            self.cx.run_until_parked_with_frame();
        }

        fn key(&mut self, key: &str) {
            self.cx.simulate_keystrokes(key);
            self.wait(60);
        }

        fn shows(&mut self) -> bool {
            self.with(|editor, _, _| editor.selection_toolbar().is_some())
        }

        fn selected(&mut self) -> String {
            self.with(|editor, _, _| {
                let (start, end) = editor.selected_chars();
                editor.document.rope().slice(start..end).to_string()
            })
        }

        /// Where the toolbar's content is from the frame's corner.
        fn place(&mut self) -> Point<Pixels> {
            self.with(|editor, window, cx| editor.selection_toolbar().expect("the toolbar").read(cx).origin(cx) - window.bounds().origin)
        }

        fn buttons(&mut self) -> Vec<String> {
            self.with(|editor, _, cx| {
                editor.selection_toolbar().expect("the toolbar").read(cx).buttons().iter().map(|button| button.id.to_string()).collect()
            })
        }
    }

    #[gpui::test]
    fn text_selected_by_dragging_shows_it_under_its_line(cx: &mut TestAppContext) {
        let mut tried = Tried::new("one.rs", TEXT, cx);
        tried.drag((1, 8), (1, 13));
        assert!(tried.shows());
        assert_eq!(tried.selected(), "words");
        let (at, line_height) = (tried.at(1, 8), tried.with(|editor, _, cx| editor.metrics(cx).line_height_px()));
        let place = tried.place();
        assert!((place.x - at.x).abs() <= px(1.5), "{place:?} for {at:?}");
        assert!((place.y - (at.y + line_height / 2. + px(VERTICAL_OFFSET))).abs() <= px(1.), "{place:?} for {at:?}");
        assert_eq!(tried.buttons(), [SHOW_ACTIONS, EXTRACT, SURROUND, COMMENT, MORE]);
        assert!(tried.with(|editor, window, _| editor.focus_handle.is_focused(window)));
    }

    #[gpui::test]
    fn escape_hides_it_and_keeps_the_selection(cx: &mut TestAppContext) {
        let mut tried = Tried::new("one.rs", TEXT, cx);
        tried.drag((1, 8), (1, 13));
        tried.with(|editor, window, cx| editor.perform(&jolt_ui::PerformAction { id: "EditorEscape".into() }, window, cx));
        tried.wait(60);
        assert!(!tried.shows());
        assert_eq!(tried.selected(), "words");
        // The same text again doesn't show it, unless nothing was selected in between.
        tried.drag((1, 13), (1, 8));
        assert_eq!(tried.selected(), "words");
        assert!(!tried.shows());
        tried.drag((3, 0), (3, 0));
        tried.drag((1, 13), (1, 8));
        assert!(tried.shows());
    }

    #[gpui::test]
    fn a_press_typing_and_a_double_click_leave_none(cx: &mut TestAppContext) {
        let mut tried = Tried::new("one.rs", TEXT, cx);
        tried.drag((1, 8), (1, 13));
        let elsewhere = tried.at(3, 0);
        tried.cx.simulate_mouse_down(elsewhere, MouseButton::Left, Modifiers::none());
        assert!(!tried.shows());
        tried.cx.simulate_mouse_up(elsewhere, MouseButton::Left, Modifiers::none());
        tried.wait(60);
        assert!(!tried.shows());

        tried.drag((2, 8), (2, 12));
        assert!(tried.shows());
        tried.key("x");
        assert!(!tried.shows());

        let word = tried.at(1, 10);
        for click_count in 1..=2 {
            let (button, position, modifiers) = (MouseButton::Left, word, Modifiers::none());
            tried.cx.simulate_event(MouseDownEvent { button, position, modifiers, click_count, first_mouse: false });
            tried.cx.simulate_event(gpui::MouseUpEvent { button, position, modifiers, click_count });
        }
        tried.wait(60);
        assert_eq!(tried.selected(), "words");
        assert!(!tried.shows());
    }

    #[gpui::test]
    fn it_can_be_turned_off_and_isnt_in_plain_text(cx: &mut TestAppContext) {
        let mut plain = Tried::new("one.txt", "some words\n", cx);
        plain.drag((0, 0), (0, 4));
        assert!(!plain.shows());
        let mut minimal = Tried::new("one.json", "{ \"some\": 1 }\n", cx);
        minimal.drag((0, 3), (0, 7));
        assert_eq!(minimal.buttons(), [SHOW_ACTIONS, SURROUND, COMMENT, MORE]);

        let mut tried = Tried::new("one.rs", TEXT, cx);
        tried.drag((1, 8), (1, 13));
        assert!(tried.shows());
        tried.cx.update(|_, cx| HIDE_SELECTION_TOOLBAR.set(jolt_ui::advanced_settings::Value::Flag(true), cx));
        tried.with(|_, _, cx| cx.notify());
        tried.wait(60);
        assert!(!tried.shows());
        tried.drag((1, 8), (1, 11));
        assert!(!tried.shows());
    }

    #[gpui::test]
    fn it_moves_with_the_text_and_leaves_with_it(cx: &mut TestAppContext) {
        let mut tried = Tried::new("one.rs", &TEXT.repeat(60), cx);
        tried.drag((13, 8), (13, 13));
        let before = tried.place();
        tried.with(|editor, _, cx| {
            editor.scroll.y = px(44.);
            cx.notify();
        });
        tried.wait(60);
        assert_eq!(tried.place(), before - point(px(0.), px(44.)));
        tried.with(|editor, _, cx| {
            editor.scroll.y = px(1500.);
            cx.notify();
        });
        tried.wait(60);
        assert!(!tried.shows());
    }
}
