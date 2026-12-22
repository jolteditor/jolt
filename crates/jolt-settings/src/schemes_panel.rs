// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/schemes/AbstractSchemesPanel.java
// - platform/platform-impl/src/com/intellij/application/options/schemes/SimpleSchemesPanel.java
// - platform/platform-impl/src/com/intellij/application/options/schemes/AbstractSchemeActions.java
// - platform/platform-impl/src/com/intellij/application/options/schemes/EditableSchemesCombo.java
// - platform/platform-impl/src/com/intellij/application/options/schemes/SchemesComboRenderer.kt
// - platform/platform-impl/src/com/intellij/application/options/schemes/SchemeNameGenerator.java

//! A row to choose a scheme in and to duplicate, rename, restore and delete schemes with: a combo box,
//! which a field takes the place of while a name is typed, the scheme's description behind a help
//! icon, a button with the actions, and a message.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, Styled as _, Subscription, Window, div, point, px,
};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent, ItemStyle};
use jolt_ui::form::BorderedField;
use jolt_ui::help_tooltip::{Alignment, HelpTooltip};
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::{ActionTexts, ContextMenu};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::{ActionButton, ActiveTheme as _, FontMetrics, PerformAction};

/// `EditableSchemesCombo.COMBO_WIDTH`, and the combo box's and the field's height.
const COMBO_WIDTH: f32 = 200.;
const HEIGHT: f32 = 34.;
/// `createSchemeDescriptionLabel`'s border, before the help icon.
const HELP_LEFT: f32 = 6.;
/// `createControlsPanel`'s gaps before and after the toolbar.
const BEFORE_TOOLBAR: f32 = 4.;
const AFTER_TOOLBAR: f32 = 9.;
/// `JBPopup.showUnderneathOf`: the popup's distance from the component's left.
const UNDERNEATH_X: f32 = 2.;
/// `HINT_FOREGROUND` and `ERROR_MESSAGE_FOREGROUND`: `JBColor.GRAY` and `Color.RED`.
const HINT: u32 = 0x808080;
const ERROR: u32 = 0xFF0000;

const DUPLICATE: &str = "duplicate";
const RENAME: &str = "rename";
const RESET: &str = "reset";
const DELETE: &str = "delete";

const APPLICATION_BUNDLE: &str = "messages.ApplicationBundle";
const IDE_BUNDLE: &str = "messages.IdeBundle";

/// A scheme as the panel shows it.
#[derive(Clone, Debug, Default)]
pub struct Scheme {
    pub name: SharedString,
    pub display_name: SharedString,
    pub description: Option<SharedString>,
    pub indent: usize,
    /// Whether it can be renamed, restored and deleted; one that can't shows in bold
    /// (`useBoldForNonRemovableSchemes`).
    pub editable: bool,
    /// Whether it has changes to restore (`differsFromDefault`).
    pub differs: bool,
}

pub enum SchemesEvent {
    Selected(usize),
    Duplicate(String),
    Rename(String),
    Reset,
    Delete,
}

/// What a typed name is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Naming {
    Copy,
    Rename,
}

pub struct SchemesPanel {
    schemes: Vec<Scheme>,
    combo: Entity<ComboBox>,
    /// `myNameEditorField` and `myNameEditData`: the name it began with.
    field: Entity<TextField>,
    naming: Option<(Naming, String)>,
    /// The message while no name is typed.
    info: Option<SharedString>,
    error: Option<SharedString>,
    menu: ContextMenu,
    /// `myRootPanel`, which has the focus once a name was typed.
    focus: FocusHandle,
    blur: Option<Subscription>,
}

impl EventEmitter<SchemesEvent> for SchemesPanel {}

fn text(bundle: &str, key: &str, args: &[&str], cx: &gpui::App) -> SharedString {
    ActionTexts::message(bundle, key, args, cx).unwrap_or_default()
}

/// `SchemeNameGenerator.getUniqueName`.
fn unique_name(preferred: &str, exists: impl Fn(&str) -> bool) -> String {
    const COPY: &str = "copy";
    if !exists(preferred) {
        return preferred.to_owned();
    }
    let base = preferred.trim_end_matches(|c: char| c.is_ascii_digit());
    let base = match base {
        "" => preferred,
        base => base,
    };
    let base = if base.ends_with(COPY) { base.to_owned() } else { format!("{preferred} {COPY}") };
    if !exists(&base) {
        return base;
    }
    (1..).map(|index| format!("{base}{index}")).find(|name| !exists(name)).expect("a free name")
}

impl SchemesPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let combo = cx.new(|cx| {
            let mut combo = ComboBox::new(Vec::new(), 0, cx);
            combo.set_width(COMBO_WIDTH);
            combo.set_list_popup();
            combo
        });
        cx.subscribe(&combo, |_, _, ComboBoxEvent::Changed(index): &ComboBoxEvent, cx| cx.emit(SchemesEvent::Selected(*index))).detach();
        let field = cx.new(TextField::new);
        cx.subscribe(&field, |this, _, _: &TextFieldEvent, cx| this.validate(cx)).detach();
        Self {
            schemes: Vec::new(),
            combo,
            field,
            naming: None,
            info: None,
            error: None,
            menu: ContextMenu::default(),
            focus: cx.focus_handle(),
            blur: None,
        }
    }

    /// `resetSchemes` and `selectScheme`, with the message beside them.
    pub fn set_schemes(&mut self, schemes: Vec<Scheme>, selected: usize, info: Option<SharedString>, cx: &mut Context<Self>) {
        let names = schemes.iter().map(|scheme| scheme.display_name.clone()).collect();
        let styles = schemes
            .iter()
            .map(|scheme| ItemStyle { bold: !scheme.editable, indent: scheme.indent, tooltip: scheme.description.clone() })
            .collect();
        self.combo.update(cx, |combo, cx| {
            combo.set_items(names, selected, cx);
            combo.set_styles(styles, cx);
        });
        self.schemes = schemes;
        self.info = info;
        cx.notify();
    }

    fn selected(&self, cx: &gpui::App) -> Option<&Scheme> {
        self.schemes.get(self.combo.read(cx).selected())
    }

    /// `validateSchemeName`.
    fn name_error(&self, name: &str, initial: &str, cx: &gpui::App) -> Option<SharedString> {
        if name == initial {
            None
        } else if name.trim().is_empty() {
            Some(text(IDE_BUNDLE, "error.empty.name", &[], cx))
        } else if self.schemes.iter().any(|scheme| scheme.name == name || scheme.display_name == name) {
            Some(text(IDE_BUNDLE, "error.name.already.exists", &[], cx))
        } else {
            None
        }
    }

    /// `validateOnTyping`.
    fn validate(&mut self, cx: &mut Context<Self>) {
        let Some((_, initial)) = &self.naming else { return };
        self.error = self.name_error(self.field.read(cx).text(), initial, cx);
        cx.notify();
    }

    fn start_edit(&mut self, naming: Naming, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.field.update(cx, |field, cx| {
            field.set_text(&name, cx);
            field.move_to_end(cx);
        });
        self.naming = Some((naming, name));
        let focus = self.field.focus_handle(cx);
        if self.blur.is_none() {
            self.blur = Some(cx.on_blur(&focus, window, |this, window, cx| this.stop_edit(window, cx)));
        }
        window.focus(&focus, cx);
        cx.notify();
    }

    /// `stopEdit`: takes the name if it is valid.
    fn stop_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((naming, initial)) = self.naming.clone() else { return };
        let name = self.field.read(cx).text().to_owned();
        self.error = self.name_error(&name, &initial, cx);
        if self.error.is_none() {
            self.cancel_edit(window, cx);
            match naming {
                Naming::Copy => cx.emit(SchemesEvent::Duplicate(name)),
                Naming::Rename if name != initial => cx.emit(SchemesEvent::Rename(name)),
                Naming::Rename => {}
            }
        }
        cx.notify();
    }

    /// `cancelEdit`.
    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        if self.naming.take().is_some() && self.field.focus_handle(cx).is_focused(window) {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn field_action(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            "EditorEnter" => self.stop_edit(window, cx),
            "EditorEscape" => self.cancel_edit(window, cx),
            _ => cx.propagate(),
        }
    }

    /// `ShowSchemesActionsListAction`: the actions the scheme takes, in a popup under the button.
    fn show_actions(&mut self, button: &Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scheme) = self.selected(cx).cloned() else { return };
        let item = |id: &'static str, text: SharedString| ListItem::new(id, text);
        let application = |key: &str| text(APPLICATION_BUNDLE, key, &[], cx);
        let mut items = vec![item(DUPLICATE, application("settings.editor.scheme.copy"))];
        if scheme.editable {
            items.push(item(RENAME, text("messages.ActionsBundle", "action.RenameAction.text", &[], cx)));
            items.push(item(RESET, application("settings.editor.scheme.reset")).enabled(scheme.differs));
            items.push(item(DELETE, application("settings.editor.scheme.delete")));
        }
        let entries = items.into_iter().map(ListEntry::Item).collect();
        let position = point(button.left() + px(UNDERNEATH_X), button.bottom());
        ContextMenu::show_list(self, |this| &mut this.menu, None, entries, position, Self::choose, window, cx);
    }

    fn choose(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scheme) = self.selected(cx).cloned() else { return };
        match id.as_ref() {
            DUPLICATE => {
                let exists = |name: &str| self.schemes.iter().any(|scheme| scheme.name == name || scheme.display_name == name);
                let name = unique_name(&scheme.display_name, exists);
                self.start_edit(Naming::Copy, name, window, cx);
            }
            RENAME => self.start_edit(Naming::Rename, scheme.name.to_string(), window, cx),
            RESET => {
                self.cancel_edit(window, cx);
                cx.emit(SchemesEvent::Reset);
            }
            DELETE => {
                self.cancel_edit(window, cx);
                self.delete(&scheme, window, cx);
            }
            _ => {}
        }
    }

    /// `deleteScheme`: once confirmed.
    fn delete(&mut self, scheme: &Scheme, window: &mut Window, cx: &mut Context<Self>) {
        // `getSchemeTypeName`.
        let kind = text(APPLICATION_BUNDLE, "editbox.scheme.type.name", &[], cx);
        let options = AlertOptions {
            title: text(IDE_BUNDLE, "dialog.title.delete.0", &[&kind], cx),
            message: text(IDE_BUNDLE, "message.do.you.want.to.delete.0.1", &[&scheme.name, &kind.to_lowercase()], cx),
            options: vec![text(IDE_BUNDLE, "button.delete", &[], cx), "&Cancel".into()],
            default: 0,
            icon: AlertIcon::Question,
            do_not_ask: None,
            help: false,
        };
        let this = cx.weak_entity();
        let answered = move |choice: Option<usize>, cx: &mut gpui::App| {
            if choice == Some(0) {
                this.update(cx, |_, cx| cx.emit(SchemesEvent::Delete)).ok();
            }
        };
        AlertDialog::show(options, window, answered, cx);
    }
}

impl Render for SchemesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let description = self.selected(cx).and_then(|scheme| scheme.description.clone());
        let help = description.map(|description| {
            let tooltip = HelpTooltip::new("").description(description).location(Alignment::HelpButton);
            let label = div().id("scheme-description").relative().child(jolt_ui::form::context_help());
            div().flex_none().pl(px(HELP_LEFT)).child(tooltip.install_on(label, "scheme-description", window, cx))
        });
        let naming = self.naming.is_some();
        let hint = text(IDE_BUNDLE, "hint.scheme.editing", &[], cx);
        let (message, color) = match &self.error {
            Some(error) => (Some(error.clone()), ERROR),
            None => (if naming { Some(hint) } else { self.info.clone() }, HINT),
        };
        let this = cx.weak_entity();
        let tooltip = text(IDE_BUNDLE, "action.presentation.AbstractSchemesPanel.text", &[], cx);
        let button = ActionButton::new("schemes-actions", "expui/general/settings.svg").dropdown(true).tooltip(tooltip).on_click_bounds(
            move |bounds, window, cx| {
                this.update(cx, |this, cx| this.show_actions(bounds, window, cx)).ok();
            },
        );
        div()
            .track_focus(&self.focus)
            .h(px(HEIGHT))
            .flex()
            .items_center()
            .child(if naming {
                div()
                    .flex_none()
                    .on_action(cx.listener(Self::field_action))
                    .child(BorderedField::new(self.field.clone(), COMBO_WIDTH))
                    .into_any_element()
            } else {
                self.combo.clone().into_any_element()
            })
            .children(help)
            .child(div().flex_none().w(px(BEFORE_TOOLBAR)))
            // `showInfo` hides the toolbar.
            .when(!naming, |row| row.child(button))
            .child(div().flex_none().w(px(AFTER_TOOLBAR)))
            .children(message.map(|message| {
                // `BoxLayout`: the label's middle, rounded down, on the row's.
                let theme = cx.theme();
                let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
                let top = HEIGHT as i32 / 2 - metrics.height / 2;
                let baseline = metrics.label_baseline(top, metrics.height);
                let text = jolt_ui::form::text_at(message, 0., baseline, theme.ui_font_size, gpui::rgb(color).into(), cx);
                div().relative().flex_1().h_full().child(text)
            }))
            .children(self.menu.render(window))
    }
}

#[cfg(test)]
mod tests {
    use super::unique_name;

    #[test]
    fn makes_unique_names() {
        let name = |preferred: &str, taken: &[&str]| unique_name(preferred, |name| taken.contains(&name));
        assert_eq!(name("macOS", &[]), "macOS");
        assert_eq!(name("macOS", &["macOS"]), "macOS copy");
        assert_eq!(name("macOS copy", &["macOS copy"]), "macOS copy1");
        assert_eq!(name("macOS copy1", &["macOS copy", "macOS copy1"]), "macOS copy2");
        assert_eq!(name("Visual Studio 2022", &["Visual Studio 2022"]), "Visual Studio 2022 copy");
    }
}
