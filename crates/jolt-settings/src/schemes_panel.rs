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
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, Styled as _, Subscription, Window, div, point, px,
};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent, ItemStyle};
use jolt_ui::form::BorderedField;
use jolt_ui::label_balloon::LabelBalloons;
use jolt_ui::link_label::{ACTION_FOCUS_INSET, LinkLabel};
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::ContextMenu;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::text_metrics::{java_string_width, shorten_with_ellipsis};
use jolt_ui::tool_window_balloon::MessageType;
use jolt_ui::{ActionButton, ActiveTheme as _, FontMetrics, PerformAction};

use crate::text::text;

/// `EditableSchemesCombo.COMBO_WIDTH`.
const COMBO_WIDTH: f32 = 200.;
/// `createSchemeDescriptionLabel`'s border, before the help icon.
const HELP_LEFT: f32 = 6.;
/// `createControlsPanel`'s gaps before and after the toolbar.
const BEFORE_TOOLBAR: f32 = 4.;
const AFTER_TOOLBAR: f32 = 9.;
/// Its gaps after the label, after the link and the comment before it, and after the help icon.
const AFTER_LABEL: f32 = 10.;
const AFTER_LINK: f32 = 4.;
/// `ActionToolbarImpl.getMinimumSize`, the width of the button for the actions that don't fit.
const TOOLBAR_MIN_WIDTH: f32 = 16.;
const AFTER_HELP: f32 = 9.;
/// The width of a context help icon.
const HELP_WIDTH: f32 = 16.;
/// How long a scheme's name may be in the list, and what stays of its end (`SchemesComboRenderer`).
const LONGEST_NAME: usize = 100;
const NAME_END: usize = 20;
/// `BalloonBuilder.setFadeoutTime`.
const STATUS_TIME: std::time::Duration = std::time::Duration::from_secs(5);
/// `JBPopup.showUnderneathOf`: the popup's distance from the component's left.
pub(crate) const UNDERNEATH_X: f32 = 2.;
/// `ERROR_MESSAGE_FOREGROUND`: `Color.RED`.
const ERROR: u32 = 0xFF0000;

const DUPLICATE: &str = "duplicate";
const RENAME: &str = "rename";
const RESET: &str = "reset";
const DELETE: &str = "delete";
const EXPORT: &str = "export";
const IMPORT: &str = "import";
const EDIT: &str = "edit";

const APPLICATION_BUNDLE: &str = "messages.ApplicationBundle";
const IDE_BUNDLE: &str = "messages.IdeBundle";

/// A scheme as the panel shows it.
#[derive(Clone, Debug, Default)]
pub struct Scheme {
    pub name: SharedString,
    pub display_name: SharedString,
    pub description: Option<SharedString>,
    pub indent: usize,
    /// Whether it can be renamed and deleted (`canDeleteScheme`).
    pub own: bool,
    /// Whether its changes can be taken back (`canResetScheme`).
    pub restorable: bool,
    /// Whether it has changes to restore (`differsFromDefault`).
    pub differs: bool,
    /// Whether it is the theme's (`isDefaultScheme`).
    pub is_default: bool,
    /// The line above it, with this text (`schemeSeparators`).
    pub separator: Option<SharedString>,
}

/// Which actions a panel has (`createSchemeActions`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SchemeActions {
    #[default]
    Edit,
    /// Also exporting and importing.
    EditAndTransfer,
    /// Those of a page that only chooses a scheme: one that opens the page for editing, exporting and importing
    /// (`EditorSchemesPanel`).
    Transfer,
}

/// A link after the actions (`createActionLink`), with a comment before it.
#[derive(Clone, Debug)]
pub struct SchemeLink {
    pub text: SharedString,
    pub comment: Option<SharedString>,
}

/// What sets one panel apart from others (what the subclasses of `AbstractSchemesPanel` override).
#[derive(Clone, Debug, Default)]
pub struct SchemesStyle {
    /// `getComboBoxLabel`.
    pub label: Option<SharedString>,
    /// Whether schemes that can't be deleted are bold (`useBoldForNonRemovableSchemes`).
    pub bold_if_fixed: bool,
    /// Whether changed schemes have another color (`highlightNonDefaultSchemes`).
    pub marks_changed: bool,
    pub actions: SchemeActions,
    /// `getContextHelpLabelText`.
    pub help: Option<SharedString>,
}

pub enum SchemesEvent {
    Selected(usize),
    Duplicate(String),
    Rename(String),
    Reset,
    Delete,
    Export,
    Import,
    /// The link was clicked.
    Link,
    /// The scheme is to be edited on its own page.
    Edit,
}

/// What a typed name is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Naming {
    Copy,
    Rename,
}

pub struct SchemesPanel {
    style: SchemesStyle,
    link: Option<SchemeLink>,
    /// A disabled panel's scheme can't be changed.
    enabled: bool,
    balloons: LabelBalloons<Self>,
    /// Where the button with the actions is.
    toolbar: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// The row's width at the last paint.
    room: std::rc::Rc<std::cell::Cell<f32>>,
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

fn text_width(text: &str, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    java_string_width(text, &jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window).into()
}

/// `SchemeNameGenerator.getUniqueName`.
pub fn unique_name(preferred: &str, exists: impl Fn(&str) -> bool) -> String {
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
    pub fn new(style: SchemesStyle, cx: &mut Context<Self>) -> Self {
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
            style,
            link: None,
            enabled: true,
            balloons: LabelBalloons::new(|this: &mut Self| &mut this.balloons),
            toolbar: Default::default(),
            room: Default::default(),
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
        let names = schemes.iter().map(|scheme| shorten_with_ellipsis(&scheme.display_name, LONGEST_NAME, NAME_END).into()).collect();
        let default = text(IDE_BUNDLE, "scheme.theme.default", &[], cx);
        let secondary = schemes.iter().map(|scheme| scheme.is_default.then(|| default.clone())).collect();
        let separators = schemes.iter().enumerate().filter_map(|(index, scheme)| Some((index, scheme.separator.clone()?))).collect();
        self.combo.update(cx, |combo, cx| {
            combo.set_items(names, selected, cx);
            combo.set_separators(separators);
            combo.set_secondary(secondary, cx);
        });
        self.schemes = schemes;
        self.info = info;
        self.show_styles(cx);
        cx.notify();
    }

    /// `getSchemeAttributes`.
    fn show_styles(&mut self, cx: &mut Context<Self>) {
        let theme = cx.theme();
        let modified = theme.color_or("ComboBox.modifiedItemForeground", if theme.is_dark() { 0x589DF6 } else { 0x0000FF });
        let style = |scheme: &Scheme| ItemStyle {
            bold: self.style.bold_if_fixed && !scheme.own,
            indent: scheme.indent,
            tooltip: scheme.description.clone(),
            color: (self.style.marks_changed && scheme.restorable && scheme.differs).then_some(modified),
            disabled: false,
        };
        let styles = self.schemes.iter().map(style).collect();
        self.combo.update(cx, |combo, cx| combo.set_styles(styles, cx));
    }

    /// Enables or disables the panel, which has that link (`setEnabled`, `updateActionLinkContainer`).
    pub fn set_enabled(&mut self, enabled: bool, link: Option<SchemeLink>, cx: &mut Context<Self>) {
        (self.enabled, self.link) = (enabled, link);
        self.combo.update(cx, |combo, cx| combo.set_enabled(enabled, cx));
        cx.notify();
    }

    /// A balloon above the actions (`showStatus`).
    pub fn show_status(&mut self, message: SharedString, kind: MessageType, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = self.toolbar.get();
        let quarter = |length: Pixels| px((f32::from(length) as i32 / 4) as f32);
        let at = bounds.origin + point(quarter(bounds.size.width), quarter(bounds.size.height));
        self.balloons.show_message(kind, message, at, jolt_ui::balloon::Position::Above, STATUS_TIME, window, cx);
    }

    /// The name of the scheme at `index`.
    pub fn name(&self, index: usize) -> Option<String> {
        self.schemes.get(index).map(|scheme| scheme.name.to_string())
    }

    /// Whether a scheme has that name (`containsScheme`).
    pub fn has(&self, name: &str) -> bool {
        self.schemes.iter().any(|scheme| scheme.name == name || scheme.display_name == name)
    }

    /// Its width with nothing after the actions.
    pub fn width(&self, window: &Window, cx: &App) -> f32 {
        let label = self.style.label.as_ref().map_or(0., |label| {
            let theme = cx.theme();
            let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
            f32::from(java_string_width(label, &font, theme.ui_font_size, window)) + AFTER_LABEL
        });
        label + COMBO_WIDTH + BEFORE_TOOLBAR + jolt_ui::action_toolbar::BUTTON_WIDTH + AFTER_TOOLBAR
    }

    /// The least width of the row: the box shows the whole scheme (`BoxLayout.minimumLayoutSize`).
    pub fn minimum_width(&self, window: &Window, cx: &App) -> f32 {
        let combo = self.minimum_box_width(window, cx) - COMBO_WIDTH;
        self.width(window, cx) + combo + TOOLBAR_MIN_WIDTH - jolt_ui::action_toolbar::BUTTON_WIDTH + self.width_after_toolbar(window, cx)
    }

    /// The least width of the box, or of the field in its place (`CardLayout.minimumLayoutSize`).
    fn minimum_box_width(&self, window: &Window, cx: &App) -> f32 {
        self.combo.read(cx).natural_width(window, cx).max(COMBO_WIDTH)
    }

    /// The width of the link and the help icon.
    fn width_after_toolbar(&self, window: &Window, cx: &App) -> f32 {
        let text_width = |text: &str| text_width(text, window, cx);
        let link = self.link.as_ref().map_or(0., |link| {
            let comment = link.comment.as_ref().map_or(0., |comment| text_width(comment) + AFTER_LINK);
            comment + text_width(&link.text) + 2. * ACTION_FOCUS_INSET + AFTER_LINK
        });
        let help = if self.style.help.is_some() { HELP_WIDTH + AFTER_HELP } else { 0. };
        link + help
    }

    /// The width the box or the field gets with `message` in the row: where the row is too narrow for what its parts prefer,
    /// each gives up its share of what it has over its least width, or takes what it has under it
    /// (`SizeRequirements.calculateTiledPositions`).
    fn box_width(&self, message: Option<&str>, window: &Window, cx: &App) -> f32 {
        let toolbar = if self.naming.is_some() { 0. } else { jolt_ui::action_toolbar::BUTTON_WIDTH };
        let message = message.map_or(0., |message| text_width(message, window, cx));
        let preferred = self.width(window, cx) - jolt_ui::action_toolbar::BUTTON_WIDTH + toolbar;
        let preferred = preferred + self.width_after_toolbar(window, cx) + message;
        let room = self.room.get();
        let box_play = COMBO_WIDTH - self.minimum_box_width(window, cx);
        let play = box_play + (toolbar - TOOLBAR_MIN_WIDTH).max(0.);
        if room <= 0. || preferred <= room || play == 0. {
            return COMBO_WIDTH;
        }
        (COMBO_WIDTH - (preferred - room).min(play) / play * box_play).trunc()
    }

    fn selected(&self, cx: &App) -> Option<&Scheme> {
        self.schemes.get(self.combo.read(cx).selected())
    }

    /// `validateSchemeName`.
    fn name_error(&self, name: &str, initial: &str, cx: &App) -> Option<SharedString> {
        if name == initial {
            None
        } else if name.trim().is_empty() {
            Some(text(IDE_BUNDLE, "error.empty.name", &[], cx))
        } else if self.has(name) {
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
        let mut entries = Vec::new();
        if self.style.actions == SchemeActions::Transfer {
            entries.push(ListEntry::Item(item(EDIT, text(IDE_BUNDLE, "combobox.editor.color.scheme.edit", &[], cx))));
            entries.push(ListEntry::Separator);
        } else {
            entries.push(ListEntry::Item(item(DUPLICATE, application("settings.editor.scheme.copy")).enabled(self.enabled)));
            if scheme.own {
                entries.push(ListEntry::Item(item(RENAME, text("messages.ActionsBundle", "action.RenameAction.text", &[], cx))));
            }
            if scheme.restorable {
                entries.push(ListEntry::Item(item(RESET, application("settings.editor.scheme.reset")).enabled(scheme.differs)));
            }
            if scheme.own {
                entries.push(ListEntry::Item(item(DELETE, application("settings.editor.scheme.delete")).enabled(self.enabled)));
            }
        }
        if self.style.actions != SchemeActions::Edit {
            let kind = application("editbox.scheme.type.name");
            // `createImportExportAction`: the only kind of file needs no choice.
            let export = format!("{}...", application("settings.editor.scheme.export"));
            let import = format!("{}...", text(APPLICATION_BUNDLE, "settings.editor.scheme.import", &[&kind], cx));
            entries.push(ListEntry::Item(item(EXPORT, export.into())));
            if self.style.actions == SchemeActions::EditAndTransfer {
                entries.push(ListEntry::Separator);
            }
            entries.push(ListEntry::Item(item(IMPORT, import.into())));
        }
        let position = point(button.left() + px(UNDERNEATH_X), button.bottom());
        ContextMenu::show_list(self, |this| &mut this.menu, None, entries, position, Self::choose, window, cx);
    }

    fn choose(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scheme) = self.selected(cx).cloned() else { return };
        match id.as_ref() {
            DUPLICATE => {
                let name = unique_name(&scheme.display_name, |name| self.has(name));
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
            EXPORT | IMPORT => {
                self.cancel_edit(window, cx);
                cx.emit(if id == EXPORT { SchemesEvent::Export } else { SchemesEvent::Import });
            }
            EDIT => cx.emit(SchemesEvent::Edit),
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
            options: vec![text(IDE_BUNDLE, "button.delete", &[], cx), "Cancel".into()],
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
            let label = jolt_ui::form::context_help_for("scheme-description", description, window, cx);
            div().flex_none().pl(px(HELP_LEFT)).child(label)
        });
        let help_label = self.style.help.clone().map(|help| {
            let label = jolt_ui::form::context_help_for("schemes-help", help, window, cx);
            div().flex_none().w(px(HELP_WIDTH + AFTER_HELP)).child(label)
        });
        let place = {
            let toolbar = self.toolbar.clone();
            gpui::canvas(move |at, _, _| toolbar.set(at), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
        };
        let balloons = self.balloons.render(&cx.entity(), window, cx);
        // `BoxLayout`: a label's middle, rounded down, on the row's.
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let label_top = jolt_ui::combo_box::height(cx) as i32 / 2 - metrics.height / 2;
        let baseline = metrics.label_baseline(label_top, metrics.height);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let label = |text: SharedString, color: gpui::Hsla, after: f32, window: &Window| {
            let width = f32::from(java_string_width(&text, &font, theme.ui_font_size, window));
            let text = jolt_ui::form::text_at(text, 0., baseline, theme.ui_font_size, color, cx);
            div().flex_none().relative().h_full().w(px(width + after)).child(text)
        };
        let title = self.style.label.clone().map(|text| label(text, theme.color_or("Label.foreground", 0xDFE1E5), AFTER_LABEL, window));
        let link = self.link.clone().map(|link| {
            let grey = theme.color_or("Label.disabledForeground", 0x5A5D63);
            let comment = link.comment.map(|comment| label(comment, grey, AFTER_LINK, window));
            let clicked = cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.emit(SchemesEvent::Link));
            let link = LinkLabel::new("schemes-link", link.text).action().on_click(clicked);
            let link = div().flex_none().h_full().px(px(ACTION_FOCUS_INSET)).mr(px(AFTER_LINK)).pt(px(label_top as f32)).child(link);
            div().flex_none().h_full().flex().children(comment).child(link)
        });
        let room = {
            let room = self.room.clone();
            let this = cx.weak_entity();
            let measured = move |at: Bounds<Pixels>, _: &mut Window, cx: &mut App| {
                if room.replace(at.size.width.into()) != f32::from(at.size.width) {
                    this.update(cx, |_, cx| cx.notify()).ok();
                }
            };
            gpui::canvas(measured, |_, _, _, _| {}).absolute().top_0().left_0().size_full()
        };
        let naming = self.naming.is_some();
        let hint = text(IDE_BUNDLE, "hint.scheme.editing", &[], cx);
        let (message, color) = match &self.error {
            Some(error) => (Some(error.clone()), gpui::rgb(ERROR).into()),
            None => (if naming { Some(hint) } else { self.info.clone() }, jolt_ui::color_util::gray()),
        };
        let box_width = self.box_width(message.as_deref(), window, cx);
        self.combo.update(cx, |combo, _| combo.set_width(box_width));
        let this = cx.weak_entity();
        let tooltip = text(IDE_BUNDLE, "action.presentation.AbstractSchemesPanel.text", &[], cx);
        let button = ActionButton::new("schemes-actions", "expui/general/settings.svg").dropdown(true).tooltip(tooltip).on_click_bounds(
            move |bounds, window, cx| {
                this.update(cx, |this, cx| this.show_actions(bounds, window, cx)).ok();
            },
        );
        div()
            .track_focus(&self.focus)
            .h(px(jolt_ui::combo_box::height(cx)))
            .relative()
            .flex()
            .items_center()
            .child(room)
            .children(title)
            .child(if naming {
                div()
                    .flex_none()
                    .on_action(cx.listener(Self::field_action))
                    .child(BorderedField::new(self.field.clone(), box_width))
                    .into_any_element()
            } else {
                self.combo.clone().into_any_element()
            })
            .children(help)
            .child(div().flex_none().w(px(BEFORE_TOOLBAR)))
            // `showInfo` hides the toolbar.
            .when(!naming, |row| row.child(div().relative().flex_none().child(button).child(place)))
            .child(div().flex_none().w(px(AFTER_TOOLBAR)))
            .children(link)
            .children(help_label)
            .children(message.map(|message| {
                let theme = cx.theme();
                let text = jolt_ui::form::text_at(message, 0., baseline, theme.ui_font_size, color, cx);
                div().relative().flex_1().h_full().child(text)
            }))
            .children(self.menu.render(window))
            .children(balloons)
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
