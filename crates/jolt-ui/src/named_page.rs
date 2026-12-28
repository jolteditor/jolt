// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/openapi/ui/NamedConfigurable.java.

//! The page of a named item (`NamedConfigurable`): a field with its name over its settings. A name that can't be is told by a wavy line
//! under the field's label, and is not taken.

use std::rc::Rc;

use gpui::{
    AnyView, App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Window, div, px,
};

use crate::error_label::ErrorLabel;
use crate::form::{BorderedField, field_height};
use crate::popup_menu::ActionTexts;
use crate::text_field::{TextField, TextFieldEvent};

/// The border of the name's row, from the top, sides and bottom.
const NAME_BORDER: (f32, f32, f32) = (10., 10., 6.);
/// `AbstractLayout`'s gaps.
const HGAP: f32 = 10.;
const VGAP: f32 = 5.;
/// The name's field gets no narrower (its `GridConstraints`' preferred width, as its column may not shrink).
const LEAST_FIELD_WIDTH: f32 = 150.;

/// The name was changed to this one (`setDisplayName`).
pub struct Renamed(pub String);

/// What is wrong with a name (`checkName`).
pub type CheckName = Rc<dyn Fn(&str, &App) -> Option<SharedString>>;

pub struct NamedPage {
    /// Its name, for one that can be renamed.
    name: Option<Entity<TextField>>,
    check: CheckName,
    error: Option<SharedString>,
    settings: AnyView,
    /// What is right of the name, and its width (`createTopRightComponent`). The field has the rest.
    top_right: Option<(AnyView, f32)>,
    least_settings_width: f32,
}

impl EventEmitter<Renamed> for NamedPage {}

impl NamedPage {
    /// `name` is none for an item that can't be renamed.
    pub fn new(name: Option<&str>, settings: AnyView, cx: &mut Context<Self>) -> Self {
        let name = name.map(|name| {
            let field = cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(name, cx);
                field.move_to_end(cx);
                field
            });
            cx.subscribe(&field, |this, _, event, cx| {
                if matches!(event, TextFieldEvent::Changed) {
                    this.changed(cx);
                }
            })
            .detach();
            field
        });
        let check = |name: &str, cx: &App| {
            let empty = || ActionTexts::message("messages.IdeBundle", "error.name.cannot.be.empty", &[], cx);
            name.is_empty().then(|| empty().unwrap_or_else(|| "Name cannot be empty".into()))
        };
        Self { name, check: Rc::new(check), error: None, settings, top_right: None, least_settings_width: 0. }
    }

    /// Another check of the name, in place of one that it isn't empty.
    pub fn with_check(mut self, check: impl Fn(&str, &App) -> Option<SharedString> + 'static) -> Self {
        self.check = Rc::new(check);
        self
    }

    pub fn with_top_right(mut self, component: AnyView, width: f32) -> Self {
        self.top_right = Some((component, width));
        self
    }

    /// The width that the settings need at least.
    pub fn with_least_settings_width(mut self, width: f32) -> Self {
        self.least_settings_width = width;
        self
    }

    /// The width it needs at least (`getMinimumSize`).
    pub fn least_width(&self, window: &Window, cx: &App) -> f32 {
        let name = self.name.as_ref().map_or(0., |_| {
            let (label, _) = ErrorLabel::size(&Self::label(cx), window, cx);
            let top_right = self.top_right.as_ref().map_or(0., |(_, width)| width + HGAP);
            2. * NAME_BORDER.1 + label + HGAP + LEAST_FIELD_WIDTH + top_right
        });
        name.max(self.least_settings_width)
    }

    fn label(cx: &App) -> String {
        let text = ActionTexts::message("messages.CommonBundle", "name.label.text", &[], cx).unwrap_or_else(|| "Na&me:".into());
        crate::mnemonic::replace_mnemonic_ampersand(&text)
    }

    pub fn name_field(&self) -> Option<&Entity<TextField>> {
        self.name.as_ref()
    }

    /// What is wrong with the name in the field.
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Shows a name given elsewhere (`updateName`).
    pub fn set_name(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(field) = self.name.clone().filter(|field| field.read(cx).text() != name) {
            field.update(cx, |field, cx| {
                field.set_text(name, cx);
                field.move_to_end(cx);
            });
            self.error = (self.check)(name, cx);
            cx.notify();
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.name.as_ref().map(|field| field.read(cx).text().trim().to_owned()) else { return };
        self.error = (self.check)(&name, cx);
        if self.error.is_none() {
            cx.emit(Renamed(name));
        }
        cx.notify();
    }

    fn name_row(&self, field: &Entity<TextField>, cx: &App) -> impl IntoElement + use<> {
        let text = Self::label(cx);
        let error = self.error.clone();
        let (field, top_right) = (field.clone(), self.top_right.clone());
        let row = crate::size_aware(move |size, window, cx| {
            let (label_width, label_height) = ErrorLabel::size(&text, window, cx);
            let label = ErrorLabel::new("name-label", text);
            let label = match error {
                Some(error) => label.error(error, ErrorLabel::red(cx)),
                None => label,
            };
            let height = f32::from(size.height);
            // `GridLayoutManager`: in whole pixels.
            let top = ((height - label_height) / 2.).floor();
            let field_left = label_width + HGAP;
            let room = f32::from(size.width) - field_left;
            let field_width = room - top_right.as_ref().map_or(0., |(_, width)| width + HGAP);
            let right = top_right.map(|(view, width)| div().absolute().right_0().w(px(width)).top_0().bottom_0().child(view));
            let field = div().absolute().left(px(field_left)).top_0().child(BorderedField::new(field, field_width));
            div().relative().size_full().child(div().absolute().left_0().top(px(top)).child(label)).child(field).children(right)
        });
        div()
            .flex_none()
            .w_full()
            .pt(px(NAME_BORDER.0))
            .px(px(NAME_BORDER.1))
            .pb(px(NAME_BORDER.2))
            .mb(px(VGAP))
            .child(div().w_full().h(px(field_height(cx))).child(row))
    }
}

impl Render for NamedPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.name.as_ref().map(|field| self.name_row(field, cx));
        div().size_full().flex().flex_col().children(name).child(div().flex_1().min_h_0().w_full().child(self.settings.clone()))
    }
}
