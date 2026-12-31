// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationHintEditorPane.java
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationScrollPane.java
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationWindowMoveListener.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/impl/DefaultPopupContext.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/impl/DocumentationManager.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/impl/popup.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/impl/quickSearch.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/impl/SecondaryPopupContext.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/ui/DocumentationPopupUI.kt
// - platform/platform-impl/src/com/intellij/ui/popup/AbstractPopup.java (guessBestPopupLocation)

//! Quick Documentation: a popup with the documentation of what is at the caret. It has the focus, and can be moved,
//! resized and scrolled. Beside a popup with a search in it, it shows what is selected there, which keeps the focus.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, Render, SharedString, Size, Styled as _, Task, Window, div, point, px, size,
};
use jolt_editor::{CodeEditingSettings, Editor};
use jolt_settings::window_state;
use jolt_ui::documentation_font_size::{DocumentationFontSize, FontSizePopup};
use jolt_ui::documentation_pane::{
    self, Documentation, DocumentationPane, EditSource, MenuChoice, MenuState, OpenLink, PaneState, PlacedPane,
};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionTexts, ContextMenu};
use jolt_ui::popup_window::{self, GivenSize, PopupCornerType, Side};
use jolt_ui::window_mouse::{self, WindowMouse, resize_zones};
use jolt_util::machine_path::MachinePathBuf;

/// `NEW_JAVADOC_LOCATION_AND_SIZE`.
const DIMENSION_KEY: &str = "javadoc.popup.new";
/// `ShowQuickDocInfoAction`.
pub(crate) const ACTION: &str = "QuickJavaDoc";
/// How long the popup waits to have something to show (`DEFAULT_UI_RESPONSE_TIMEOUT`).
const WAIT: Duration = Duration::from_millis(300);
/// A size kept from before must be larger than this (`useStoredSize`).
const LEAST_KEPT: f32 = 50.;
/// The least size of the window, that of its scroll pane.
const MINIMUM: Size<f32> = Size { width: 18., height: 19. };

/// Shows the documentation of what is at the caret of `editor`, in the project at `root`. The task is what waits for it.
pub(crate) fn show(editor: &Entity<Editor>, root: MachinePathBuf, window: &mut Window, cx: &mut App) -> Option<Task<()>> {
    let (provider, offset) = (editor.read(cx).documentation_provider()?, editor.read(cx).caret_offset());
    let asked = provider(offset, cx)?;
    let asked = cx.background_spawn(async move { asked.await.map(|found| found.documentation) });
    let editor = editor.clone();
    Some(window.spawn(cx, async move |cx| {
        let (contents, rest) = first_contents(asked, cx.background_executor()).await;
        let popup = cx.update(|window, cx| {
            let place = Place::at_caret(editor.read(cx), window, cx);
            let popup = cx.new(|cx| DocumentationPopup::new(contents.documentation(cx), place, None, root, window, cx));
            open(&popup, None, window, cx);
            popup
        });
        if let (Ok(popup), Some(rest)) = (popup, rest) {
            let found = rest.await;
            cx.update(|frame, cx| {
                let documentation = Contents::Found(found).documentation(cx);
                popup.update(cx, |popup, cx| popup.set_documentation(documentation, None, frame, cx));
            })
            .ok();
        }
    }))
}

/// What there is to show once it is known, or after a while, and then what is still to come.
async fn first_contents(
    mut asked: Task<Option<Documentation>>,
    executor: &gpui::BackgroundExecutor,
) -> (Contents, Option<Task<Option<Documentation>>>) {
    match gpui::FutureExt::with_timeout(&mut asked, WAIT, executor).await {
        Ok(found) => (Contents::Found(found), None),
        Err(_) => (Contents::Fetching, Some(asked)),
    }
}

/// What to show the documentation of (`DocumentationRequest`).
pub(crate) struct Request {
    pub documentation: Task<Option<Documentation>>,
    /// Goes to it.
    pub source: Option<EditSource>,
}

/// The documentation beside a popup with a search in it, of what is selected there (`QuickSearchPopupContext`).
pub(crate) struct SearchDocumentation {
    root: MachinePathBuf,
    /// The window of the search.
    search: AnyWindowHandle,
    /// Called once the popup has lost the focus, but not to the search.
    left: Rc<dyn Fn(&mut App)>,
    popup: Option<Entity<DocumentationPopup>>,
    asked: Option<Task<()>>,
}

impl SearchDocumentation {
    pub fn new(root: MachinePathBuf, search: AnyWindowHandle, left: Rc<dyn Fn(&mut App)>) -> Self {
        Self { root, search, left, popup: None, asked: None }
    }

    fn shown(&self, cx: &App) -> Option<&Entity<DocumentationPopup>> {
        self.popup.as_ref().filter(|popup| !popup.read(cx).closed)
    }

    /// Whether it shows or is about to.
    pub fn is_open(&self, cx: &App) -> bool {
        self.asked.is_some() || self.shown(cx).is_some()
    }

    pub fn has_focus(&self, cx: &App) -> bool {
        self.shown(cx).is_some_and(|popup| popup.read(cx).has_focus(cx))
    }

    /// `DocumentationManager.actionPerformed`: gives the popup that shows the focus, else shows one.
    pub fn show(&mut self, request: Option<Request>, cx: &mut Context<Self>) {
        match (self.shown(cx), request) {
            (Some(popup), _) => popup.clone().update(cx, |popup, cx| popup.take_focus(cx)),
            (None, Some(request)) => self.ask(request, cx),
            (None, None) => {}
        }
    }

    /// `updatePopup`: something else is selected. Closes with nothing selected.
    pub fn select(&mut self, request: Option<Request>, cx: &mut Context<Self>) {
        match request {
            Some(request) => self.ask(request, cx),
            None => _ = self.close(cx),
        }
    }

    fn ask(&mut self, Request { documentation, source }: Request, cx: &mut Context<Self>) {
        self.asked = Some(cx.spawn(async move |this, cx| {
            let (contents, rest) = first_contents(documentation, cx.background_executor()).await;
            this.update(cx, |this, cx| this.put(contents, source.clone(), cx)).ok();
            if let Some(rest) = rest {
                let found = rest.await;
                this.update(cx, |this, cx| this.put(Contents::Found(found), source, cx)).ok();
            }
            this.update(cx, |this, _| this.asked = None).ok();
        }));
    }

    fn put(&mut self, contents: Contents, source: Option<EditSource>, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        // The search may be busy with what has led here.
        let search = self.search;
        cx.defer(move |cx| {
            let put = |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    let documentation = contents.documentation(cx);
                    if let Some(popup) = this.shown(cx) {
                        popup.clone().update(cx, |popup, cx| popup.set_documentation(documentation, source, window, cx));
                        return;
                    }
                    let place = Place::Beside(window.bounds());
                    let root = this.root.clone();
                    let popup = cx.new(|cx| DocumentationPopup::new(documentation, place, source, root, window, cx));
                    open(&popup, Some(this.left.clone()), window, cx);
                    this.popup = Some(popup);
                })
                .ok()
            };
            search.update(cx, put).ok();
        });
    }

    /// The search has another size (`BaseAdjustingPopupBoundsHandler.componentResized`).
    pub fn place(&self, search: &mut Window, cx: &mut Context<Self>) {
        if let Some(popup) = self.shown(cx) {
            let place = Place::Beside(search.bounds());
            popup.clone().update(cx, |popup, cx| {
                popup.place = place;
                popup.move_to(place.bounds(popup.bounds.size.map(f32::from), search, cx), cx);
            });
        }
    }

    /// Closes the popup, or doesn't show the one to come. False if there is none.
    pub fn close(&mut self, cx: &mut Context<Self>) -> bool {
        let asked = self.asked.take().is_some();
        let Some(popup) = self.shown(cx).cloned() else { return asked };
        popup.update(cx, |popup, cx| popup.close(cx));
        true
    }
}

/// `DocumentationPageContent`.
enum Contents {
    Fetching,
    Found(Option<Documentation>),
}

impl Contents {
    fn documentation(self, cx: &App) -> Documentation {
        let message = |key| {
            let description = ActionTexts::message("messages.CodeInsightBundle", key, &[], cx).unwrap_or_default().to_string();
            Documentation { description, ..Documentation::default() }
        };
        match self {
            Self::Fetching => message("javadoc.fetching.progress"),
            Self::Found(found) => {
                found.filter(|documentation| !documentation.is_empty()).unwrap_or_else(|| message("no.documentation.found"))
            }
        }
    }
}

/// Where a popup goes.
#[derive(Clone, Copy)]
pub(crate) enum Place {
    /// Under or over the caret's line on the screen.
    Line { under: gpui::Point<Pixels>, line_top: Pixels },
    /// Beside another popup.
    Beside(Bounds<Pixels>),
}

impl Place {
    pub(crate) fn at_caret(editor: &Editor, window: &Window, cx: &App) -> Self {
        let origin = window.bounds().origin;
        Self::Line { under: origin + editor.popup_position(cx), line_top: origin.y + editor.popup_line_top(cx) }
    }

    /// `getLocationAboveEditorLineIfPopupIsClippedAtTheBottom`, then `moveToFit`; `AdjusterPopupBoundsHandler`.
    pub(crate) fn bounds(self, size: Size<f32>, frame: &Window, cx: &App) -> Bounds<Pixels> {
        let (mut origin, line_top) = match self {
            Self::Line { under, line_top } => (under, line_top),
            Self::Beside(other) => {
                // `ScreenUtil.getScreenRectangle` of where the other popup is.
                let screen = popup_window::allowed_bounds_at(other.origin, cx).or_else(|| popup_window::allowed_bounds(frame, cx));
                // No display is known while they are all off.
                let under = Bounds::new(point(other.left(), other.bottom()), size.map(px));
                let screen = screen.unwrap_or_else(|| other.union(&under).dilate(popup_window::BESIDE_GAP));
                return popup_window::beside(other, &[Side::Right, Side::Left, Side::Bottom], size.map(px), screen);
            }
        };
        let above = line_top - px(size.height);
        if let Some(allowed) = popup_window::allowed_bounds(frame, cx)
            && origin.y + px(size.height) > allowed.bottom()
            && above >= px(0.)
        {
            origin.y = above;
        }
        let origin = popup_window::shown_at(origin, popup_window::default_content_border(cx));
        Bounds::new(popup_window::fitted(origin, size, frame, cx), size.map(px))
    }
}

struct DocumentationPopup {
    documentation: Documentation,
    pane: PlacedPane,
    state: PaneState,
    /// The size the user gave it (`manuallyResized`).
    resized: bool,
    bounds: Bounds<Pixels>,
    given: GivenSize,
    place: Place,
    root: MachinePathBuf,
    frame: AnyWindowHandle,
    window: Option<AnyWindowHandle>,
    focus: FocusHandle,
    source: Option<EditSource>,
    menu: ContextMenu,
    mouse: Entity<WindowMouse>,
    /// The slider for the font's size while it shows.
    font_size: FontSizePopup,
    closed: bool,
    left: Option<Rc<dyn Fn(&mut App)>>,
    _subscriptions: [gpui::Subscription; 2],
}

/// Opens the popup; one beside a search has something to do once it is `left`.
fn open(popup: &Entity<DocumentationPopup>, left: Option<Rc<dyn Fn(&mut App)>>, frame: &mut Window, cx: &mut App) {
    let display = frame.display(cx).map(|display| display.id());
    let options = popup_window::resizable_options(frame, popup.read(cx).bounds, display, MINIMUM);
    let options = gpui::WindowOptions { focus: left.is_none(), ..options };
    let border = popup_window::default_border(cx);
    let owned = popup_window::Owned::by(frame);
    let popup = popup.clone();
    cx.open_window(options, move |window, cx| {
        popup_window::configure(window, PopupCornerType::RoundedWindow, Some(border), cx);
        popup.update(cx, |this, cx| {
            let own = window.window_handle();
            this.window = Some(own);
            // `setCancelOnClickOutside`, but for its own menu. Which window is active is known once that settles.
            let stays = |this: &DocumentationPopup, cx: &App| {
                let in_search = this.is_beside() && cx.active_window() == Some(this.frame);
                in_search || this.menu.is_open() || this.font_size.has_focus(cx)
            };
            match left {
                None => popup_window::close_on_focus_lost(owned, window, cx, stays, |this, cx| this.close(cx)),
                Some(left) => {
                    this.left = Some(left);
                    popup_window::close_on_focus_lost(owned, window, cx, stays, |this, cx| {
                        if let Some(left) = this.left.clone() {
                            cx.defer(move |cx| left(cx));
                        }
                    });
                }
            }
            cx.observe_window_bounds(window, |this, window, cx| this.window_changed(window, cx)).detach();
        });
        if !popup.read(cx).is_beside() {
            let focus = popup.focus_handle(cx);
            window.focus(&focus, cx);
        }
        popup
    })
    .detach();
}

/// What the window has around its content.
pub(crate) fn frame_width(cx: &App) -> f32 {
    2. * popup_window::border_inset(popup_window::default_content_border(cx))
}

fn pane(documentation: &Documentation, window: &Window, cx: &App) -> DocumentationPane {
    let highlight = |language: Option<&str>, code: &str| jolt_editor::code_spans(language, code, cx);
    DocumentationPane::new(documentation, documentation_pane::background(cx), &highlight, window, cx)
}

/// Lays the documentation out at its own size, or in a window of the size `kept`.
fn laid_out(documentation: &Documentation, kept: Option<Size<f32>>, window: &Window, cx: &App) -> (PlacedPane, Size<f32>) {
    let (pane, around) = (pane(documentation, window, cx), frame_width(cx));
    let width = kept.map_or_else(|| pane.preferred_width(), |kept| kept.width - around);
    let mut pane = pane.place(width, window, cx);
    if let Some(kept) = kept {
        pane.height = kept.height - around;
    }
    let size = size(width + around, pane.height + around);
    (pane, size)
}

impl DocumentationPopup {
    fn new(
        documentation: Documentation,
        place: Place,
        source: Option<EditSource>,
        root: MachinePathBuf,
        frame: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kept = window_state::restore(&root, DIMENSION_KEY, frame, cx).map(|(_, bounds)| bounds.size.map(f32::from));
        let kept = kept.filter(|kept| kept.width > LEAST_KEPT && kept.height > LEAST_KEPT);
        let (pane, size) = laid_out(&documentation, kept, frame, cx);
        let (this, focus) = (cx.weak_entity(), cx.focus_handle());
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            this.update(cx, |this, cx| {
                if this.window == Some(window.window_handle()) && this.key(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        let frame_window = frame.window_handle();
        // `PopupUpdateEvent.FontChanged`.
        let font = cx.observe_global::<DocumentationFontSize>(move |_, cx| {
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                frame_window.update(cx, |_, frame, cx| this.update(cx, |this, cx| this.lay_out(frame, cx)).ok()).ok();
            });
        });
        Self {
            documentation,
            pane,
            state: Self::pane_state(source.clone(), focus.clone(), cx),
            resized: kept.is_some(),
            bounds: place.bounds(size, frame, cx),
            given: GivenSize::new(size, size),
            place,
            root,
            frame: frame.window_handle(),
            window: None,
            focus,
            source,
            left: None,
            menu: ContextMenu::default(),
            mouse: cx.new(|_| WindowMouse::default()),
            font_size: FontSizePopup::default(),
            closed: false,
            _subscriptions: [keys, font],
        }
    }

    /// `updatePopup`: other contents, in a window of the size for them unless the user gave it one.
    fn set_documentation(&mut self, documentation: Documentation, source: Option<EditSource>, frame: &mut Window, cx: &mut Context<Self>) {
        self.documentation = documentation;
        self.source = source;
        self.state = Self::pane_state(self.source.clone(), self.focus.clone(), cx);
        self.lay_out(frame, cx);
    }

    /// A new pane's state. Going to the source closes the popup.
    fn pane_state(source: Option<EditSource>, focus: FocusHandle, cx: &mut Context<Self>) -> PaneState {
        let this = cx.weak_entity();
        let source = source.map(|source| -> EditSource {
            Rc::new(move |window, cx| {
                source(window, cx);
                let this = this.clone();
                cx.defer(move |cx| drop(this.update(cx, |this, cx| this.close(cx))));
            })
        });
        PaneState::new(cx).focused_by(focus).with_source(source)
    }

    /// Whether it is beside a search, which has the focus at first.
    fn is_beside(&self) -> bool {
        matches!(self.place, Place::Beside(_))
    }

    fn has_focus(&self, cx: &App) -> bool {
        self.window.is_some_and(|window| cx.active_window() == Some(window)) || self.font_size.has_focus(cx)
    }

    /// `DocumentationPopupFocusService.focusExistingPopup`.
    fn take_focus(&mut self, cx: &mut Context<Self>) {
        let (Some(window), focus) = (self.window, self.focus.clone()) else { return };
        cx.defer(move |cx| {
            let take = |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
                window.activate_window();
                window.focus(&focus, cx);
            };
            window.update(cx, take).ok();
        });
    }

    fn lay_out(&mut self, frame: &mut Window, cx: &mut Context<Self>) {
        let kept = self.resized.then(|| self.bounds.size.map(f32::from));
        let (pane, size) = laid_out(&self.documentation, kept, frame, cx);
        self.pane = pane;
        if !self.resized {
            self.move_to(self.place.bounds(size, frame, cx), cx);
        }
        cx.notify();
    }

    fn move_to(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.given = GivenSize::new(bounds.size.map(f32::from), self.bounds.size.map(f32::from));
        self.bounds = bounds;
        if let Some(own) = self.window {
            cx.defer(move |cx| {
                own.update(cx, |_, window, cx| window_mouse::move_window(window, window.bounds(), bounds, cx)).ok();
            });
        }
    }

    /// `PopupResizeListener`.
    fn window_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = window.bounds();
        self.bounds.origin = now.origin;
        if self.closed || !self.given.is_changed(now.size.map(f32::from)) {
            return;
        }
        self.bounds = now;
        self.resized = true;
        self.pane = laid_out(&self.documentation, Some(now.size.map(f32::from)), window, cx).0;
        self.keep_size(Some(now), window, cx);
        cx.notify();
    }

    /// `DimensionService.setSize`; without `bounds` the size is forgotten.
    fn keep_size(&self, bounds: Option<Bounds<Pixels>>, window: &Window, cx: &mut Context<Self>) {
        let (Some(display), root, frame) = (window.display(cx), self.root.clone(), self.frame) else { return };
        let bounds = bounds.unwrap_or(Bounds::new(window.bounds().origin, Size::default()));
        cx.defer(move |cx| {
            frame.update(cx, |_, frame, cx| window_state::store_bounds(&root, DIMENSION_KEY, bounds, display.as_ref(), frame, cx)).ok();
        });
    }

    /// `restoreSize`.
    fn restore_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resized = false;
        let (pane, size) = laid_out(&self.documentation, None, window, cx);
        self.pane = pane;
        self.keep_size(None, window, cx);
        self.move_to(self.place.bounds(size, window, cx), cx);
        cx.notify();
    }

    /// Whether `stroke` is a key of the pane, or Escape.
    fn key(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.is_open() || self.state.menu_is_open(cx) {
            return false;
        }
        if stroke.key == "escape" && !stroke.modifiers.modified() {
            if !self.font_size.close(cx) {
                self.close(cx);
            }
            return true;
        }
        // `use-shortcut-of="EditSource"`.
        if ActionKeystrokes::matches("EditSource", stroke, cx) && self.state.edit_source(window, cx) {
            return true;
        }
        let open = Self::open_link(cx);
        let taken = self.pane.key(&self.state, stroke, &open, window, cx);
        if taken {
            cx.notify();
        }
        taken
    }

    /// What following a link does.
    fn open_link(cx: &Context<Self>) -> OpenLink {
        let this = cx.weak_entity();
        Rc::new(move |link, _, cx| {
            if documentation_pane::is_absolute(link) {
                cx.open_url(link);
                let this = this.clone();
                // A key follows one while the popup is busy with it.
                cx.defer(move |cx| drop(this.update(cx, |this, cx| this.close(cx))));
            }
        })
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        self.font_size.close(cx);
        if self.is_beside() && self.has_focus(cx) {
            let search = self.frame;
            cx.defer(move |cx| drop(search.update(cx, |_, window, _| window.activate_window())));
        }
        if let Some(window) = self.window.take() {
            cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.remove_window())));
        }
    }

    /// The menu under the button in the corner.
    fn show_menu(&mut self, button: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = |this: &Self, cx: &App| {
            let shows_on_hover = CodeEditingSettings::get(cx).documentation_on_hover;
            let (resized, selected) = (this.resized, this.state.has_selection(cx));
            documentation_pane::menu(MenuState { shows_on_hover, resized, selected, ..MenuState::default() }, cx)
        };
        let shown = entries(self, cx);
        // `AbstractPopup.defaultPointUnderneathOf`.
        let at = point(button.left() + px(2.), button.bottom());
        let chosen = |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match MenuChoice::of(&id) {
            Some(MenuChoice::ShowOnHover) => {
                let shows = CodeEditingSettings::get(cx).documentation_on_hover;
                CodeEditingSettings::show_documentation_on_hover(!shows, cx)
            }
            Some(MenuChoice::AdjustFontSize) => FontSizePopup::show(this, |this| &mut this.font_size, Self::close, window, cx),
            Some(MenuChoice::RestoreSize) => this.restore_size(window, cx),
            Some(MenuChoice::Copy) => this.state.copy(cx),
            // Only beside a list of suggestions.
            Some(MenuChoice::ShowInCompletion) | None => {}
        };
        ContextMenu::show_list(self, |this| &mut this.menu, None, shown, at, chosen, window, cx);
        ContextMenu::keep_list_for_toggles(self, |this| &mut this.menu, move |this, _, cx| entries(this, cx), window, cx);
    }
}

impl Focusable for DocumentationPopup {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DocumentationPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = Self::open_link(cx);
        let this = cx.weak_entity();
        let more: documentation_pane::OpenMenu =
            Rc::new(move |button, window, cx| drop(this.update(cx, |this, cx| this.show_menu(button, window, cx))));
        let content = self.pane.render(&self.state, &open, Some(&more), window, cx);
        div()
            .relative()
            .size_full()
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                this.font_size.close(cx);
                if this.is_beside() && !window.is_window_active() {
                    this.take_focus(cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, window, cx| this.mouse.update(cx, |mouse, cx| mouse.press_to_move(event, window, cx))),
            )
            .child(popup_window::bordered(popup_window::default_content_border(cx), content))
            .child(resize_zones(&self.mouse, MINIMUM))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    struct Search;

    impl Render for Search {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn request(text: Option<&str>, opened: &Rc<Cell<usize>>) -> Request {
        let documentation = text.map(|text| Documentation { definition: Some(text.into()), ..Documentation::default() });
        let opened = opened.clone();
        Request { documentation: Task::ready(documentation), source: Some(Rc::new(move |_, _| opened.set(opened.get() + 1))) }
    }

    fn definition(shown: &Entity<SearchDocumentation>, cx: &mut VisualTestContext) -> Option<String> {
        cx.run_until_parked_with_frame();
        shown.read_with(cx, |this, cx| this.shown(cx).and_then(|popup| popup.read(cx).documentation.definition.clone()))
    }

    #[gpui::test]
    fn documentation_beside_a_search_follows_it(cx: &mut TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let (_, mut cx) = cx.add_window_view(|_, _| Search);
        let cx = &mut cx;
        let (opened, left) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let search = cx.update(|window, _| {
            window.activate_window();
            window.window_handle()
        });
        let on_left = left.clone();
        let shown = cx.new(|_| SearchDocumentation::new("/".into(), search, Rc::new(move |_| on_left.set(on_left.get() + 1))));

        // An action has none.
        shown.update(cx, |this, cx| this.show(None, cx));
        assert_eq!(definition(&shown, cx), None);
        shown.update(cx, |this, cx| this.show(Some(request(Some("one"), &opened)), cx));
        assert_eq!(definition(&shown, cx).as_deref(), Some("one"));
        assert!(!shown.read_with(cx, |this, cx| this.has_focus(cx)));
        shown.update(cx, |this, cx| this.select(Some(request(Some("two"), &opened)), cx));
        assert_eq!(definition(&shown, cx).as_deref(), Some("two"));
        assert_eq!(cx.windows().len(), 2);

        // Asked for again, it gets the focus, and Escape gives it back.
        shown.update(cx, |this, cx| this.show(Some(request(Some("two"), &opened)), cx));
        cx.run_until_parked_with_frame();
        assert!(shown.read_with(cx, |this, cx| this.has_focus(cx)));
        let popup = shown.read_with(cx, |this, cx| this.shown(cx).cloned()).expect("the popup");
        popup.update(cx, |popup, cx| popup.close(cx));
        assert_eq!(definition(&shown, cx), None);
        assert_eq!((cx.windows().len(), cx.update(|_, cx| cx.active_window()), left.get()), (1, Some(search), 0));

        // Nothing selected closes it, what has no documentation doesn't.
        shown.update(cx, |this, cx| this.show(Some(request(Some("one"), &opened)), cx));
        assert!(definition(&shown, cx).is_some());
        shown.update(cx, |this, cx| this.select(Some(request(None, &opened)), cx));
        cx.run_until_parked_with_frame();
        assert!(shown.read_with(cx, |this, cx| this.is_open(cx)));
        shown.update(cx, |this, cx| this.select(None, cx));
        cx.run_until_parked_with_frame();
        assert_eq!((cx.windows().len(), shown.read_with(cx, |this, cx| this.is_open(cx))), (1, false));

        // Going to the source closes it.
        shown.update(cx, |this, cx| this.show(Some(request(Some("one"), &opened)), cx));
        cx.run_until_parked_with_frame();
        let popup = shown.read_with(cx, |this, cx| this.shown(cx).cloned()).expect("the popup");
        cx.update(|window, cx| popup.update(cx, |popup, cx| assert!(popup.state.edit_source(window, cx))));
        cx.run_until_parked_with_frame();
        assert_eq!((opened.get(), cx.windows().len()), (1, 1));
    }
}
