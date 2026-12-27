// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationHintEditorPane.java
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationScrollPane.java
// - platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationWindowMoveListener.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/impl/DefaultPopupContext.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/impl/DocumentationManager.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/impl/popup.kt
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/ui/DocumentationPopupUI.kt
// - platform/platform-impl/src/com/intellij/ui/popup/AbstractPopup.java (guessBestPopupLocation)

//! Quick Documentation: a popup with the documentation of what is at the caret. It has the focus, and can be moved,
//! resized and scrolled.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, Render, SharedString, Size, Styled as _, Task, Window, div, point, px, size,
};
use jolt_editor::{CodeEditingSettings, Editor};
use jolt_settings::window_state;
use jolt_ui::documentation_font_size::{DocumentationFontSize, FontSizePopup};
use jolt_ui::documentation_pane::{self, Documentation, DocumentationPane, MenuChoice, OpenLink, PaneState, PlacedPane};
use jolt_ui::popup_menu::{ActionTexts, ContextMenu};
use jolt_ui::popup_window::{self, GivenSize, PopupCornerType};
use jolt_ui::window_mouse::{self, WindowMouse, resize_zones};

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
pub(crate) fn show(editor: &Entity<Editor>, root: PathBuf, window: &mut Window, cx: &mut App) -> Option<Task<()>> {
    let (provider, offset) = (editor.read(cx).documentation_provider()?, editor.read(cx).caret_offset());
    let mut asked = provider(offset, cx)?;
    let editor = editor.clone();
    Some(window.spawn(cx, async move |cx| {
        let executor = cx.background_executor().clone();
        let found = gpui::FutureExt::with_timeout(&mut asked, WAIT, &executor).await;
        let (contents, rest) = match found {
            Ok(found) => (Contents::Found(found.map(|found| found.documentation)), None),
            Err(_) => (Contents::Fetching, Some(asked)),
        };
        let popup = cx.update(|window, cx| {
            let place = Place::at_caret(editor.read(cx), window, cx);
            let popup = cx.new(|cx| DocumentationPopup::new(contents.documentation(cx), place, root, window, cx));
            open(&popup, window, cx);
            popup
        });
        if let (Ok(popup), Some(rest)) = (popup, rest) {
            let found = rest.await;
            cx.update(|frame, cx| {
                let documentation = Contents::Found(found.map(|found| found.documentation)).documentation(cx);
                popup.update(cx, |popup, cx| popup.set_documentation(documentation, frame, cx));
            })
            .ok();
        }
    }))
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

/// The caret's line on the screen, which the popup goes under or over.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    under: gpui::Point<Pixels>,
    line_top: Pixels,
}

impl Place {
    pub(crate) fn at_caret(editor: &Editor, window: &Window, cx: &App) -> Self {
        let origin = window.bounds().origin;
        Self { under: origin + editor.popup_position(cx), line_top: origin.y + editor.popup_line_top(cx) }
    }

    /// `getLocationAboveEditorLineIfPopupIsClippedAtTheBottom`, then `moveToFit`.
    pub(crate) fn bounds(self, size: Size<f32>, frame: &Window, cx: &App) -> Bounds<Pixels> {
        let mut origin = self.under;
        let above = self.line_top - px(size.height);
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
    root: PathBuf,
    frame: AnyWindowHandle,
    window: Option<AnyWindowHandle>,
    focus: FocusHandle,
    menu: ContextMenu,
    mouse: Entity<WindowMouse>,
    /// The slider for the font's size while it shows.
    font_size: FontSizePopup,
    closed: bool,
    _subscriptions: [gpui::Subscription; 2],
}

fn open(popup: &Entity<DocumentationPopup>, frame: &mut Window, cx: &mut App) {
    let display = frame.display(cx).map(|display| display.id());
    let options = popup_window::resizable_options(frame, popup.read(cx).bounds, display, MINIMUM);
    let border = popup_window::default_border(cx);
    let owned = popup_window::Owned::by(frame);
    let popup = popup.clone();
    cx.open_window(options, move |window, cx| {
        popup_window::configure(window, PopupCornerType::RoundedWindow, Some(border), cx);
        popup.update(cx, |this, cx| {
            let own = window.window_handle();
            this.window = Some(own);
            // `setCancelOnClickOutside`, but for its own menu. Which window is active is known once that settles.
            let stays = |this: &DocumentationPopup, cx: &App| this.menu.is_open() || this.font_size.has_focus(cx);
            popup_window::close_on_focus_lost(owned, window, cx, stays, |this, cx| this.close(cx));
            cx.observe_window_bounds(window, |this, window, cx| this.window_changed(window, cx)).detach();
        });
        let focus = popup.focus_handle(cx);
        window.focus(&focus, cx);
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
    fn new(documentation: Documentation, place: Place, root: PathBuf, frame: &mut Window, cx: &mut Context<Self>) -> Self {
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
            state: PaneState::new(cx).focused_by(focus.clone()),
            resized: kept.is_some(),
            bounds: place.bounds(size, frame, cx),
            given: GivenSize::new(size, size),
            place,
            root,
            frame: frame.window_handle(),
            window: None,
            focus,
            menu: ContextMenu::default(),
            mouse: cx.new(|_| WindowMouse::default()),
            font_size: FontSizePopup::default(),
            closed: false,
            _subscriptions: [keys, font],
        }
    }

    /// `updatePopup`: other contents, in a window of the size for them unless the user gave it one.
    fn set_documentation(&mut self, documentation: Documentation, frame: &mut Window, cx: &mut Context<Self>) {
        self.documentation = documentation;
        self.state = PaneState::new(cx).focused_by(self.focus.clone());
        self.lay_out(frame, cx);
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
        if let Some(window) = self.window.take() {
            cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.remove_window())));
        }
    }

    /// The menu under the button in the corner.
    fn show_menu(&mut self, button: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = |this: &Self, cx: &App| {
            let on_hover = CodeEditingSettings::get(cx).documentation_on_hover;
            documentation_pane::menu(on_hover, this.resized, this.state.has_selection(cx), cx)
        };
        let shown = entries(self, cx);
        // `AbstractPopup.defaultPointUnderneathOf`.
        let at = point(button.left() + px(2.), button.bottom());
        let chosen = |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match MenuChoice::of(&id) {
            Some(MenuChoice::ShowOnHover(shown)) => CodeEditingSettings::show_documentation_on_hover(shown, cx),
            Some(MenuChoice::AdjustFontSize) => FontSizePopup::show(this, |this| &mut this.font_size, Self::close, window, cx),
            Some(MenuChoice::RestoreSize) => this.restore_size(window, cx),
            Some(MenuChoice::Copy) => this.state.copy(cx),
            None => {}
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
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| _ = this.font_size.close(cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, window, cx| this.mouse.update(cx, |mouse, cx| mouse.press_to_move(event, window, cx))),
            )
            .child(popup_window::bordered(popup_window::default_content_border(cx), content))
            .child(resize_zones(&self.mouse, MINIMUM))
    }
}
