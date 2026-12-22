// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/newItemPopup/NewItemPopupUtil.java
// - platform/platform-impl/src/com/intellij/ide/ui/newItemPopup/NewItemSimplePopupPanel.java
// - platform/platform-api/src/com/intellij/openapi/ui/ComponentValidator.java (the hint)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextBorder.java (the error outline)

//! The popup that asks for a new item's name (`NewItemPopupUtil.createNewItemPopup` with
//! `NewItemSimplePopupPanel`): a title, a borderless field with "Name" in it until something is
//! typed, in a window of its own centered in its owner. Enter checks the name and applies it, or shows why not; Escape
//! or a click outside cancels.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Window, div, px,
};

use crate::text_field::{TextField, TextFieldEvent};
use crate::text_metrics::java_string_width;
use crate::title_panel::TitlePanel;
use crate::validation_popup::ValidationTooltip;
use crate::{ActiveTheme, PerformAction};

/// The field's height in the New UI, its columns (`setColumns(30)`) and its left inset.
const FIELD_HEIGHT: f32 = 32.;
const COLUMNS: f32 = 30.;
const FIELD_INSET: f32 = 13.;
/// Darcula's margin for text fields, after the left inset.
const MARGIN: f32 = 6.;
/// `Popup.Body.bottomInsetNoAd`.
const BOTTOM_INSET: f32 = 8.;
/// Darcula's text border insets (its `BW` and `LW`), which `ErrorBorder` adds while there is an
/// error, and the outline it paints then: 2 pixels wide, 2 pixels in, rounded by `Component.arc`.
const ERROR_INSET: f32 = 3.;
const OUTLINE_INSET: f32 = 2.;
const OUTLINE_WIDTH: f32 = 2.;
const OUTLINE_RADIUS: f32 = 4.;
pub enum InputPopupEvent {
    Applied(String),
    Dismissed,
}

/// What a validator says about a name (`InputValidatorEx.getErrorText`, `getWarningText`).
#[derive(Clone)]
pub enum InputMessage {
    /// The name cannot be applied.
    Error(SharedString),
    /// The name can be applied, but probably should not be.
    Warning(SharedString),
}

type Validator = Box<dyn Fn(&str) -> Option<InputMessage>>;

pub struct InputPopup {
    title: SharedString,
    field: Entity<TextField>,
    /// What is wrong with the name (`setError`, `setWarning`).
    message: Option<InputMessage>,
    /// The message's popup, over the field.
    hint: std::rc::Rc<ValidationTooltip>,
    /// The message follows the name as it is typed, rather than showing on Enter and going once
    /// the name changes.
    live: bool,
    validate: Validator,
    _subscription: Subscription,
}

impl EventEmitter<InputPopupEvent> for InputPopup {}

impl Focusable for InputPopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl InputPopup {
    /// A popup titled `title` whose name `validate` checks, on Enter or, if `live`, as it is typed.
    pub fn new(
        title: impl Into<SharedString>,
        live: bool,
        validate: impl Fn(&str) -> Option<InputMessage> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_empty_text("Name");
            field
        });
        // `DocumentAdapter.textChanged`.
        let subscription = cx.subscribe(&field, |this, field, _: &TextFieldEvent, cx| {
            this.message = if this.live { (this.validate)(field.read(cx).text()) } else { None };
            cx.notify();
        });
        Self {
            title: title.into(),
            field,
            message: None,
            hint: std::rc::Rc::new(ValidationTooltip::at_left()),
            live,
            validate: Box::new(validate),
            _subscription: subscription,
        }
    }

    pub fn initial_value(&self, value: &str, cx: &mut App) {
        self.field.update(cx, |field, cx| {
            field.set_empty_text("");
            field.set_text(value, cx)
        });
    }

    fn perform(&mut self, action: &PerformAction, _: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            "EditorEnter" => {
                let name = self.field.read(cx).text().to_owned();
                // The validators refuse an empty name with nothing to say about it.
                if name.is_empty() {
                    return;
                }
                match (self.validate)(&name) {
                    Some(InputMessage::Error(error)) => {
                        self.message = Some(InputMessage::Error(error));
                        cx.notify();
                    }
                    _ => cx.emit(InputPopupEvent::Applied(name)),
                }
            }
            "EditorEscape" => cx.emit(InputPopupEvent::Dismissed),
            _ => cx.propagate(),
        }
    }

    /// The popup's size: the header, and the field 30 columns of "m" wide after its inset.
    fn size(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let column = f32::from(java_string_width("m", &font, theme.ui_font_size, window));
        let title = TitlePanel::new(self.title.clone(), true).preferred_width(window, cx);
        gpui::size((FIELD_INSET + COLUMNS * column).max(title), TitlePanel::height(cx) + FIELD_HEIGHT + BOTTOM_INSET)
    }
}

/// Opens `popup` in a window of its own centered in `parent` (`showCenteredInCurrentWindow`). It
/// is dismissed as another of the app's windows takes the focus (`setCancelOnClickOutside`), but
/// stays while the app is inactive (`setCancelOnWindowDeactivation(false)`), and closes itself once
/// it has an answer.
pub fn show(popup: Entity<InputPopup>, parent: &mut Window, cx: &mut App) {
    let size = popup.read(cx).size(parent, cx);
    let inset = 2. * crate::popup_window::border_inset(crate::popup_window::default_content_border(cx));
    let size = gpui::size(size.width + inset, size.height + inset);
    let origin = crate::popup_window::centered(parent.bounds(), size, cx);
    let mut bounds = Bounds::new(crate::popup_window::shown_at(origin, crate::popup_window::default_content_border(cx)), size.map(px));
    if let Some(display) = parent.display(cx) {
        crate::help_tooltip::move_to_fit(&mut bounds, display.visible_bounds());
    }
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        kind: gpui::WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    // Coming back to the app by a click on the owner is a click outside too.
    popup.update(cx, |_, cx| {
        cx.observe_window_activation(parent, |_, window, cx| {
            if window.is_window_active() {
                cx.emit(InputPopupEvent::Dismissed);
            }
        })
        .detach();
    });
    let owned = std::cell::Cell::new(Some(crate::popup_window::Owned::by(parent)));
    let shown: std::rc::Rc<std::cell::Cell<Option<gpui::AnyWindowHandle>>> = Default::default();
    let answered = std::rc::Rc::new(std::cell::Cell::new(false));
    let (window, closed) = (shown.clone(), answered.clone());
    cx.subscribe(&popup, move |popup, _, cx| {
        owned.take();
        closed.set(true);
        popup.read(cx).hint.clone().close(cx);
        if let Some(window) = window.take() {
            cx.defer(move |cx| _ = window.update(cx, |_, window, _| window.remove_window()));
        }
    })
    .detach();
    let task = cx.open_window(options, move |window, cx| {
        // A heavyweight popup (`AbstractPopup.show`), showing the default border.
        let border = crate::popup_window::default_border(cx);
        crate::popup_window::configure(window, crate::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
        crate::popup_window::normal_level(window);
        popup.update(cx, |_, cx| {
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    return;
                }
                // Which window is active is known once the activation settles.
                let own = window.window_handle();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                    this.update(cx, |_, cx| {
                        let left = own.update(cx, |_, window, _| !window.is_window_active()).unwrap_or(false);
                        if left && cx.active_window().is_some() {
                            cx.emit(InputPopupEvent::Dismissed);
                        }
                    })
                    .ok();
                })
                .detach();
            })
            .detach();
            // The hint keeps its place over the field as the title is dragged.
            cx.observe_window_bounds(window, |this, _, cx| {
                this.hint.close(cx);
                cx.notify();
            })
            .detach();
        });
        let focus = popup.focus_handle(cx);
        window.focus(&focus, cx);
        popup
    });
    cx.spawn(async move |cx| {
        let Ok(window) = task.await else { return };
        if answered.get() {
            cx.update(|cx| _ = window.update(cx, |_, window, _| window.remove_window()));
        } else {
            shown.set(Some(window.into()));
        }
    })
    .detach();
}

impl Render for InputPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = self.size(window, cx);
        let focused = self.field.read(cx).has_focus(window);
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let font_size = theme.ui_font_size;
        let background = theme.color_chain(&["NewClass.Panel.background", "Popup.background"], 0x26282C);
        let header = TitlePanel::height(cx);
        let title = TitlePanel::new(self.title.clone(), true).render(size.width, window, cx);
        let warning = matches!(self.message, Some(InputMessage::Warning(_)));
        // `JBUI.CurrentTheme.Focus.errorColor` and `warningColor`.
        let outline = match (warning, focused) {
            (false, true) => theme.color_or("Component.errorFocusColor", 0x9C4E4E),
            (false, false) => theme.color_or("Component.inactiveErrorFocusColor", 0x5E3838),
            (true, true) => theme.color_or("Component.warningFocusColor", 0xC29A50),
            (true, false) => theme.color_or("Component.inactiveWarningFocusColor", 0x5E4D33),
        };
        // With a message the field takes Darcula's border insets too (`ErrorBorder`).
        let inset = if self.message.is_some() { ERROR_INSET } else { 0. };
        let field = div()
            .relative()
            .h(px(FIELD_HEIGHT))
            .w_full()
            .when(self.message.is_some(), |field| {
                // The outline `DarculaTextBorder` paints.
                field.child(
                    div().absolute().inset(px(OUTLINE_INSET)).rounded(px(OUTLINE_RADIUS)).border(px(OUTLINE_WIDTH)).border_color(outline),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(px(inset))
                    .bottom(px(inset))
                    .left(px(FIELD_INSET + inset + MARGIN))
                    .right(px(inset + MARGIN))
                    .child(self.field.clone()),
            );
        let border = crate::popup_window::border_inset(crate::popup_window::default_content_border(cx));
        // `setMessage`: the hint's bottom 6 pixels above the field's text area.
        let message = self.message.clone().map(|message| match message {
            InputMessage::Error(text) => (text.to_string(), false),
            InputMessage::Warning(text) => (text.to_string(), true),
        });
        self.hint.show(message, gpui::point(px(border), px(border + header)), inset, window, cx);
        // `setMovable(true)`: the title moves the popup.
        let title = title.id("title").on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.start_window_move());
        let content = div().child(title).child(field);
        div()
            .key_context("InputPopup")
            .on_action(cx.listener(Self::perform))
            .size_full()
            .relative()
            .bg(background)
            .font(font)
            .text_size(font_size)
            .child(crate::popup_window::bordered(crate::popup_window::default_content_border(cx), content))
    }
}
