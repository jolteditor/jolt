// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/RenamePopup.kt
// - platform/platform-impl/src/com/intellij/ui/popup/PopupFactoryImpl.java
// - platform/platform-impl/src/com/intellij/ui/BalloonImpl.java

//! A balloon with a text field for a new name, pointing at what it renames, such as a tool window's tab. Its owner draws it over
//! everything else in the frame, and removes it when it gets [`RenamePopupEvent::Closed`].

use gpui::{
    AppContext as _, Bounds, Context, Entity, EventEmitter, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Render, SharedString, Size, Styled as _, Subscription, Window, div, px,
};

use crate::balloon::{self, BalloonStyle, Position};
use crate::form::{self, BorderedField, Outline};
use crate::text_field::{TextField, TextFieldEvent};
use crate::{ActiveTheme as _, FontMetrics, PerformAction, text_metrics};

const KEY_CONTEXT: &str = "RenamePopup";
/// `Box.createVerticalStrut` between the label and the field.
const STRUT: f32 = 2.;
/// `BalloonImpl.DIALOG_ARC`, `DIALOG_TOPBOTTOM_POINTER_WIDTH` and `DIALOG_TOPBOTTOM_POINTER_LENGTH`.
const DIALOG_ARC: f32 = 6.;
const DIALOG_POINTER: (f32, f32) = (24., 16.);

pub enum RenamePopupEvent {
    Applied(String),
    /// Also after `Applied`.
    Closed,
}

pub struct RenamePopup {
    label: SharedString,
    field: Entity<TextField>,
    anchor: Bounds<Pixels>,
    /// The label's width and the field's, and the frame's size, as it opened.
    widths: Option<(f32, f32)>,
    frame: Option<Size<Pixels>>,
    is_refused: bool,
    _subscription: Subscription,
}

impl EventEmitter<RenamePopupEvent> for RenamePopup {}

impl RenamePopup {
    /// Renames `name`. `anchor` is what it points at, in the window. It takes the focus.
    pub fn new(label: impl Into<SharedString>, name: &str, anchor: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_text(name, cx);
            field.select_all(cx);
            field
        });
        let subscription = cx.subscribe(&field, |this, _, _: &TextFieldEvent, cx| {
            this.is_refused = false;
            cx.notify();
        });
        TextField::focus(&field, window, cx);
        Self { label: label.into(), field, anchor, widths: None, frame: None, is_refused: false, _subscription: subscription }
    }

    pub fn has_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.field.read(cx).has_focus(window)
    }

    fn perform(&mut self, action: &PerformAction, _: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            "EditorEnter" => {
                let name = self.field.read(cx).text().to_owned();
                if name.is_empty() {
                    self.is_refused = true;
                    return cx.notify();
                }
                cx.emit(RenamePopupEvent::Applied(name));
                cx.emit(RenamePopupEvent::Closed);
            }
            "EditorEscape" => cx.emit(RenamePopupEvent::Closed),
            _ => cx.propagate(),
        }
    }
}

impl Render for RenamePopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `setHideOnFrameResize`.
        if *self.frame.get_or_insert(window.viewport_size()) != window.viewport_size() {
            cx.defer_in(window, |_, _, cx| cx.emit(RenamePopupEvent::Closed));
        }
        let theme = cx.theme();
        let (family, size) = (theme.ui_font_family.clone(), theme.ui_font_size);
        let font = gpui::Font { weight: FontWeight::BOLD, ..crate::fonts::ui_font(&family) };
        let (label_width, width) = *self.widths.get_or_insert_with(|| {
            let label = f32::from(text_metrics::java_string_width(&self.label, &font, size, window));
            let text = text_metrics::java_string_width(self.field.read(cx).text(), &crate::fonts::ui_font(&family), size, window);
            (label, form::width_around(f32::from(text), cx).max(label))
        });
        let metrics = FontMetrics::new(&family, size, FontWeight::BOLD, cx);
        let label_height = metrics.height as f32;
        let style = BalloonStyle {
            fill: theme.color_or("Panel.background", 0x3C3F41),
            // `JBColor.DARK_GRAY` with an alpha of 75.
            border: gpui::rgba(if theme.is_dark() { 0xC0C0C04B } else { 0x4040404B }).into(),
            arc: DIALOG_ARC,
            pointer: Some(DIALOG_POINTER),
            callout_shift: 0.,
            blocks_clicks: true,
            ..BalloonStyle::tooltip(theme)
        };
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let point = (f32::from(self.anchor.origin.x) + (f32::from(self.anchor.size.width) / 2.).trunc(), f32::from(self.anchor.origin.y));
        let content = (width, label_height + STRUT + form::field_height(cx));
        let placement = balloon::place(&style, content, point, Position::Above, balloon::Pane::of(window, cx));
        let label = div()
            .absolute()
            .top(metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
            .w(px(label_width))
            .line_height(metrics.line_height())
            .whitespace_nowrap()
            .font(font)
            .text_size(size)
            .text_color(foreground)
            .child(self.label.clone());
        let field = BorderedField::new(self.field.clone(), width).outline(self.is_refused.then_some(Outline::Error));
        let content = div()
            .id("rename-popup")
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(Self::perform))
            .relative()
            .w(px(content.0))
            .h(px(content.1))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(RenamePopupEvent::Closed)))
            .child(label)
            .child(div().absolute().top(px(label_height + STRUT)).child(field));
        balloon::render(&style, &placement, 1., content.into_any_element(), window, cx)
    }
}
