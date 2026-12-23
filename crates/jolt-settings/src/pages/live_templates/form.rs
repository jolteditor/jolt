// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/LiveTemplateSettingsEditor.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/TemplateEditorUtil.java

//! The selected template's details: its key, description, text, where it applies and its options.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EventEmitter, Focusable, InteractiveElement as _, IntoElement,
    ParentElement, Pixels, Render, SharedString, Size, Styled, Subscription, Window, canvas, div, prelude::FluentBuilder as _, px, size,
};
use jolt_editor::live_templates::{ExpandKey, LiveTemplate, language_of, variable_names};
use jolt_editor::{Document, Editor, EditorEvent, EditorKind};
use jolt_ui::button::Button;
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::component_popup::ComponentPopup;
use jolt_ui::form::{BorderedField, FIELD_HEIGHT, field_width, text_at};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::titled_separator::TitledSeparator;
use jolt_ui::{ActiveTheme, FontMetrics};

use super::contexts::{self, ContextsPopup, PopupEvent};
use super::model::Model;
use super::variables;
use crate::pages::editor_general::field;
use crate::text::message;

const BUNDLE: &str = "messages.CodeInsightBundle";

/// The columns of the two fields, and a text field's least width (`TextField`'s `minimumSize`).
const KEY_COLUMNS: usize = 20;
const DESCRIPTION_COLUMNS: usize = 100;
const MIN_FIELD: f32 = 49.;
const NAME_LABELS: [&str; 2] = ["dialog.edit.template.label.abbreviation", "dialog.edit.template.label.description"];
/// How the room is shared out among the two fields (`weightx`).
const WEIGHTS: (f32, f32) = (1., 3.);
/// `GridBag.setDefaultInsets(4, 4, 4, 4)`.
const INSET: f32 = 4.;
/// The label's gap over the editor (`BorderLayout(4, 4)`), and the editor panel's size (`setPreferredSize(250, 100)`).
const LABEL_GAP: f32 = 4.;
const EDITOR_HEIGHT: f32 = 100.;
const EDITOR_WIDTH: f32 = 250.;
/// The gap between the options' label and combo box, and the empty panels beside and below (`JPanel`'s 10 by 10).
const OPTION_GAP: f32 = 4.;
const FILLER: f32 = 10.;
/// `UIUtil.DEFAULT_VGAP` between the context's label and link (`FormBuilder`).
const LINK_GAP: f32 = 4.;
/// The link's border at its sides (`DefaultLinkButtonUI.focusInsets`).
const LINK_INSET: f32 = 1.;
/// `JBUIScale.scale(4)`: the popup's gap over the link.
const POPUP_GAP: f32 = 4.;
const CHEVRON: &str = "expui/general/chevronDown.svg";
/// A label's icon and its gap.
const ICON: f32 = 16.;
const ICON_GAP: f32 = 4.;

/// The keys that expand a template, as the combo box has them.
const KEYS: [ExpandKey; 5] = [ExpandKey::Default, ExpandKey::Space, ExpandKey::Tab, ExpandKey::Enter, ExpandKey::None];

/// A box in the options.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flag {
    Reformats,
    StaticImport,
    ShortensNames,
}

impl Flag {
    fn text(self, cx: &mut App) -> SharedString {
        match self {
            Self::Reformats => message(BUNDLE, "dialog.edit.template.checkbox.reformat.according.to.style", cx),
            // `ShortenToStaticImportProcessor.getOptionName`, `JavaBundle`'s `dialog.edit.template.checkbox.use.static.import`.
            Self::StaticImport => "Use static import if possible".into(),
            Self::ShortensNames => message(BUNDLE, "dialog.edit.template.checkbox.shorten.fq.names", cx),
        }
    }

    fn of(self, template: &mut LiveTemplate) -> &mut bool {
        match self {
            Self::Reformats => &mut template.reformats,
            Self::StaticImport => &mut template.static_import,
            Self::ShortensNames => &mut template.shortens_names,
        }
    }

    /// Those that a template has (`TemplateOptionalProcessor.isVisible`).
    fn shown(template: &LiveTemplate) -> Vec<Self> {
        let is_java = contexts::applicable(template).iter().any(|context| context.id.starts_with("JAVA_"));
        let mut shown = vec![Self::Reformats];
        shown.extend(is_java.then_some(Self::StaticImport));
        shown.push(Self::ShortensNames);
        shown
    }
}

/// The template has been changed (`myNodeChanged`).
pub(super) struct Changed;

/// `LiveTemplateSettingsEditor`.
pub(super) struct TemplateForm {
    model: Rc<RefCell<Model>>,
    pub id: usize,
    key: Entity<TextField>,
    description: Entity<TextField>,
    editor: Entity<Editor>,
    expand: Entity<ComboBox>,
    /// Where the link to the contexts is in the window.
    link: Rc<Cell<Bounds<Pixels>>>,
    /// The popup with the contexts while it shows, and the size it had.
    popup: Option<Entity<ContextsPopup>>,
    popup_size: Rc<RefCell<Option<Size<Pixels>>>>,
    pub width: f32,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Changed> for TemplateForm {}

fn key_name(key: ExpandKey, default: &str, cx: &mut App) -> SharedString {
    let name = |name: &str, cx: &mut App| message(BUNDLE, &format!("template.shortcut.{name}"), cx);
    match key {
        ExpandKey::Default => message(BUNDLE, "dialog.edit.template.shortcut.default", cx).replace("{0}", default).into(),
        ExpandKey::Space => name("space", cx),
        ExpandKey::Tab => name("tab", cx),
        ExpandKey::Enter => name("enter", cx),
        ExpandKey::Custom => name("custom", cx),
        ExpandKey::None => name("none", cx),
    }
}

impl TemplateForm {
    /// The details of template `id`, `default` being the key that expands templates by default.
    pub fn new(model: Rc<RefCell<Model>>, id: usize, default: ExpandKey, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let template = model.borrow().template(id).cloned().unwrap_or_else(|| LiveTemplate::new("", "", "", ""));
        let (key, description) = (field(&template.key, cx), field(&template.description, cx));
        let editor = cx.new(|cx| {
            let document = Document::of_template(&template.text, language(&template));
            let mut editor = Editor::new(Arc::new(document), window, cx);
            editor.set_kind(EditorKind::Template, cx);
            editor
        });
        let default = key_name(default, "", cx);
        let keys = KEYS.map(|key| key_name(key, &default, cx)).to_vec();
        let selected = KEYS.iter().position(|key| *key == template.expands_with).unwrap_or(KEYS.len() - 1);
        let expand = cx.new(|cx| {
            let mut combo = ComboBox::new(keys, selected, cx);
            combo.set_default_renderer();
            combo
        });
        let subscriptions = vec![
            cx.subscribe(&key, |this, key, _: &TextFieldEvent, cx| {
                let key = key.read(cx).text().trim().to_owned();
                this.change(|template| template.key = key, cx);
            }),
            cx.subscribe(&description, |this, description, _: &TextFieldEvent, cx| {
                let description = description.read(cx).text().to_owned();
                this.change(|template| template.description = description, cx);
            }),
            cx.subscribe(&editor, |this, editor, event: &EditorEvent, cx| {
                if let EditorEvent::DocumentChanged(_) = event {
                    let text = editor.read(cx).text();
                    this.change(|template| template.set_text(text), cx);
                }
            }),
            cx.subscribe(&expand, |this, _, event: &ComboBoxEvent, cx| {
                let ComboBoxEvent::Changed(index) = event;
                this.change(|template| template.expands_with = KEYS[*index], cx);
            }),
        ];
        Self {
            model,
            id,
            key,
            description,
            editor,
            expand,
            link: Default::default(),
            popup: None,
            popup_size: Default::default(),
            width: 0.,
            _subscriptions: subscriptions,
        }
    }

    fn template(&self) -> LiveTemplate {
        self.model.borrow().template(self.id).cloned().unwrap_or_else(|| LiveTemplate::new("", "", "", ""))
    }

    fn change(&mut self, change: impl FnOnce(&mut LiveTemplate), cx: &mut Context<Self>) {
        let mut model = self.model.borrow_mut();
        let Some(template) = model.template_mut(self.id) else { return };
        let was = template.clone();
        change(template);
        if *template != was {
            drop(model);
            cx.emit(Changed);
            cx.notify();
        }
    }

    /// `focusKey`.
    pub fn focus_key(&self, window: &mut Window, cx: &mut App) {
        self.key.update(cx, |key, cx| key.select_all(cx));
        TextField::focus(&self.key, window, cx);
    }

    pub fn key_field(&self) -> &Entity<TextField> {
        &self.key
    }

    fn boxes(&self) -> Vec<Flag> {
        Flag::shown(&self.template())
    }

    fn options_height(boxes: usize, cx: &App) -> f32 {
        let (top, _, bottom) = TitledSeparator::border_insets(cx);
        top + FIELD_HEIGHT + boxes as f32 * checkbox::HEIGHT + FILLER + bottom
    }

    /// The label and the link under it.
    fn context_height(cx: &App) -> f32 {
        let line = metrics(cx).height as f32;
        2. * line + LINK_GAP
    }

    /// The form's least height with `boxes` in its options.
    pub fn least_height(boxes: usize, cx: &App) -> f32 {
        let options = Self::options_height(boxes, cx) + FIELD_HEIGHT + 4. * INSET;
        let editor = EDITOR_HEIGHT + Self::context_height(cx) + 4. * INSET;
        FIELD_HEIGHT + 2. * INSET + options.max(editor)
    }

    pub fn minimum_height(&self, cx: &App) -> f32 {
        Self::least_height(self.boxes().len(), cx)
    }

    /// The form's preferred and least width: the fields with their labels, the text beside the options.
    pub fn widths(&self, window: &Window, cx: &mut App) -> (f32, f32) {
        let names = NAME_LABELS.map(|key| message(BUNDLE, key, cx));
        let labels: f32 = names.iter().map(|label| label_width(label, window, cx)).sum::<f32>() + 8. * INSET;
        let fields = field_width(KEY_COLUMNS, window, cx) + field_width(DESCRIPTION_COLUMNS, window, cx);
        let edit = message(BUNDLE, "dialog.edit.template.button.edit.variables", cx);
        let column = self.options_width(&self.template(), window, cx).max(Button::width(&edit, window, cx));
        let text = EDITOR_WIDTH + column + 4. * INSET;
        ((labels + fields).max(text), (labels + 2. * MIN_FIELD).max(text))
    }

    /// Shows the contexts' popup, or closes it if it shows.
    fn toggle_contexts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(popup) = self.popup.take() {
            return popup.update(cx, |_, cx| cx.emit(PopupEvent::Closed));
        }
        let this = cx.weak_entity();
        let changed = move |id: &'static str, enabled: bool, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.change(|template| contexts::set(template, id, enabled), cx);
                let language = language(&this.template());
                this.editor.update(cx, |editor, cx| editor.set_template_language(language, cx));
            })
            .ok();
        };
        let tree = contexts::tree(&self.template(), changed, cx);
        let border = jolt_ui::popup_window::default_content_border(cx);
        let inset = 2. * jolt_ui::popup_window::border_inset(border);
        let mut content = contexts::preferred_size(&tree, window, cx);
        if let Some(last) = *self.popup_size.borrow() {
            content = content.max(&size(f32::from(last.width) - inset, f32::from(last.height) - inset));
        }
        let link = self.link.get();
        let origin = window.bounds().origin + gpui::point(link.right(), link.top() - px(content.height + POPUP_GAP));
        let bounds = size(content.width + inset, content.height + inset);
        let origin = jolt_ui::popup_window::fitted(jolt_ui::popup_window::shown_at(origin, border), bounds, window, cx);
        let popup = ComponentPopup {
            bounds: Bounds::new(origin, bounds.map(px)),
            stays_when_inactive: false,
            dismissed: || PopupEvent::Closed,
            closes: |_| true,
        };
        let view = cx.new(|cx| ContextsPopup::new(tree, self.popup_size.clone(), cx));
        cx.subscribe(&view, |this, view, _: &PopupEvent, cx| {
            if this.popup.as_ref() == Some(&view) {
                this.popup = None;
                cx.notify();
            }
        })
        .detach();
        self.popup = Some(view.clone());
        jolt_ui::component_popup::show(view, popup, window, cx);
    }

    /// The contexts' popup goes with the details.
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        if let Some(popup) = self.popup.take() {
            popup.update(cx, |_, cx| cx.emit(PopupEvent::Closed));
        }
    }

    fn edit_variables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let template = self.template();
        let contexts: Vec<_> = contexts::applicable(&template).iter().map(|context| context.id).collect();
        let editor = self.editor.clone();
        let this = cx.weak_entity();
        let renamed = move |old: &str, new: &str, cx: &mut App| {
            let text = editor.read(cx).text().replace(&format!("${old}$"), &format!("${new}$"));
            editor.update(cx, |editor, cx| editor.set_text(&text, 0, cx));
        };
        let done = move |variables, cx: &mut App| {
            this.update(cx, |this, cx| this.change(|template| template.variables = variables, cx)).ok();
        };
        variables::show(template.variables, &contexts, renamed, done, window, cx);
    }

    /// `createNorthPanel`.
    fn render_names(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let labels = NAME_LABELS.map(|key| message(BUNDLE, key, cx));
        let widths = [0, 1].map(|index| label_width(&labels[index], window, cx));
        let taken = widths[0] + widths[1] + 8. * INSET;
        let preferred = [field_width(KEY_COLUMNS, window, cx), field_width(DESCRIPTION_COLUMNS, window, cx)];
        let fields = shared_out(self.width - taken, preferred);
        let color = cx.theme().color_or("Label.foreground", 0xD1D3D9);
        let baseline = metrics(cx).label_baseline(INSET as i32, FIELD_HEIGHT as i32);
        let font_size = cx.theme().ui_font_size;
        let key_x = 3. * INSET + widths[0];
        let description_x = key_x + fields[0] + 2. * INSET;
        let field_x = description_x + widths[1] + 2. * INSET;
        let placed = |x: f32, field: &Entity<TextField>, width: f32| {
            div().absolute().left(px(x)).top(px(INSET)).child(BorderedField::new(field.clone(), width))
        };
        div()
            .relative()
            .flex_none()
            .h(px(FIELD_HEIGHT + 2. * INSET))
            .child(text_at(labels[0].clone(), INSET, baseline, font_size, color, cx))
            .child(placed(key_x, &self.key, fields[0]))
            .child(text_at(labels[1].clone(), description_x, baseline, font_size, color, cx))
            .child(placed(field_x, &self.description, fields[1]))
    }

    /// The width of the options' panel.
    fn options_width(&self, template: &LiveTemplate, window: &Window, cx: &mut App) -> f32 {
        let (_, left, _) = TitledSeparator::border_insets(cx);
        let label = message(BUNDLE, "dialog.edit.template.label.expand.with", cx);
        let row = label_width(&label, window, cx) + OPTION_GAP + self.expand.read(cx).preferred_width(window, cx) + OPTION_GAP + FILLER;
        let boxes = Flag::shown(template).into_iter().map(|flag| OPTION_GAP + CheckBox::width(&flag.text(cx), window, cx));
        left + boxes.fold(row, f32::max)
    }

    /// `createTemplateOptionsPanel`, and its width.
    fn render_options(&self, template: &mut LiveTemplate, window: &mut Window, cx: &mut Context<Self>) -> (AnyElement, f32) {
        let (top, left, _) = TitledSeparator::border_insets(cx);
        let label = message(BUNDLE, "dialog.edit.template.label.expand.with", cx);
        let label_width = label_width(&label, window, cx);
        let width = self.options_width(template, window, cx);
        let flags = Flag::shown(template);
        let mut boxes = Vec::new();
        for (index, flag) in flags.into_iter().enumerate() {
            let text = flag.text(cx);
            let toggle = cx.listener(move |this: &mut Self, checked: &bool, _, cx| {
                let checked = *checked;
                this.change(|template| *flag.of(template) = checked, cx);
            });
            let check = CheckBox::new(("template-option", index), text, *flag.of(template))
                .on_toggle(move |checked, window, cx| toggle(&checked, window, cx));
            let y = top + FIELD_HEIGHT + index as f32 * checkbox::HEIGHT;
            boxes.push(div().absolute().left(px(left + OPTION_GAP)).top(px(y)).child(check));
        }
        let color = cx.theme().color_or("Label.foreground", 0xD1D3D9);
        let baseline = metrics(cx).label_baseline(top as i32, FIELD_HEIGHT as i32);
        let title = TitledSeparator::new(message(BUNDLE, "dialog.edit.template.options.title", cx));
        let combo = div().absolute().left(px(left + label_width + OPTION_GAP)).top(px(top)).child(self.expand.clone());
        let panel = div()
            .relative()
            .w(px(width))
            .child(title.render_border(width, window, cx))
            .child(text_at(label, left, baseline, cx.theme().ui_font_size, color, cx))
            .child(combo)
            .children(boxes);
        (panel.into_any_element(), width)
    }

    /// `createShortContextPanel`.
    fn render_context(&self, template: &LiveTemplate, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let described = contexts::description(template, cx);
        let is_none = described.is_none();
        let text = described.unwrap_or_else(|| {
            let none = message(BUNDLE, "dialog.edit.template.no.applicable.contexts", cx);
            format!("{none}. ").into()
        });
        let metrics = metrics(cx);
        let link = message(BUNDLE, if is_none { "link.define.context" } else { "link.change.context" }, cx);
        let (link_width, link_height) = LinkLabel::size(&link, true, window, cx);
        let color = cx.theme().color_or("Label.foreground", 0xD1D3D9);
        let height = metrics.height as f32;
        let text_x = if is_none { ICON + ICON_GAP } else { 0. };
        let bounds = self.link.clone();
        let record = canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().size_full();
        let click = cx.listener(|this, _: &gpui::ClickEvent, window, cx| this.toggle_contexts(window, cx));
        div()
            .relative()
            .flex_none()
            .h(px(Self::context_height(cx)))
            .when(is_none, |label| {
                let icon = jolt_ui::icon("expui/status/warning.svg");
                label.child(div().absolute().left_0().top(px(((height - ICON) / 2.).floor())).child(icon))
            })
            .child(text_at(text, text_x, metrics.label_baseline(0, metrics.height), cx.theme().ui_font_size, color, cx))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(height + LINK_GAP))
                    .w(px(link_width + 2. * LINK_INSET))
                    .h(px(link_height))
                    .pl(px(LINK_INSET))
                    .child(record.left_0().top_0())
                    .child(LinkLabel::new("template-contexts", link).icon_after(CHEVRON).on_click(click)),
            )
    }
}

fn language(template: &LiveTemplate) -> Option<&'static str> {
    contexts::applicable(template).iter().find_map(|context| language_of(context.id))
}

fn metrics(cx: &App) -> FontMetrics {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx)
}

fn label_width(text: &str, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    f32::from(java_string_width(text, &jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window))
}

/// The two fields' widths in `room` (`GridBagLayout.ArrangeGrid`): their preferred ones if there is room for both, else the
/// least ones, each with its share of what is left.
fn shared_out(room: f32, preferred: [f32; 2]) -> [f32; 2] {
    let base = if preferred[0] + preferred[1] <= room { preferred } else { [MIN_FIELD; 2] };
    let left = room - base[0] - base[1];
    let share = |weight: f32| (left * weight / (WEIGHTS.0 + WEIGHTS.1)).trunc();
    [(base[0] + share(WEIGHTS.0)).max(0.), (base[1] + share(WEIGHTS.1)).max(0.)]
}

impl Render for TemplateForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut template = self.template();
        let names = self.render_names(window, cx).into_any_element();
        let (options, options_width) = self.render_options(&mut template, window, cx);
        let context = self.render_context(&template, window, cx).into_any_element();
        let edit = message(BUNDLE, "dialog.edit.template.button.edit.variables", cx);
        let column = options_width.max(Button::width(&edit, window, cx));
        let has_variables = !variable_names(&template.text).is_empty();
        let button = Button::new("edit-variables", edit)
            .fixed_width(column)
            .enabled(has_variables)
            .on_click(cx.listener(|this, _, window, cx| this.edit_variables(window, cx)));
        let button = div().id("edit-variables-area").child(button);
        let button = if has_variables {
            button.into_any_element()
        } else {
            let why = message(BUNDLE, "tooltip.disabled.because.the.template.has.no.variables.surrounded.with.signs", cx);
            HelpTooltip::new(why).install_on(button, "edit-variables-tip", window, cx).into_any_element()
        };
        let line = metrics(cx).height;
        let color = cx.theme().color_or("Label.foreground", 0xD1D3D9);
        let label = message(BUNDLE, "dialog.edit.template.template.text.title", cx);
        let baseline = metrics(cx).label_baseline(0, line);
        let border = cx.theme().color_or("Borders.color", 0x26282C);
        let background = jolt_ui::hsla(cx.theme().editor_scheme().default_background());
        let text = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().relative().flex_none().h(px(line as f32 + LABEL_GAP)).child(text_at(
                label,
                0.,
                baseline,
                cx.theme().ui_font_size,
                color,
                cx,
            )))
            .child(div().relative().flex_1().min_h_0().border_1().border_color(border).bg(background).child(self.editor.clone()));
        let left = div().flex_1().min_w_0().flex().flex_col().p(px(INSET)).gap(px(2. * INSET)).child(text).child(context);
        let right = div().flex_none().p(px(INSET)).flex().flex_col().gap(px(2. * INSET)).child(button).child(options);
        div().size_full().flex().flex_col().child(names).child(div().flex_1().min_h_0().flex().child(left).child(right))
    }
}

impl Focusable for TemplateForm {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.key.focus_handle(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_share_the_room() {
        // The reference's 623 wide form: 82 and 74 wide labels.
        assert_eq!(shared_out(623. - 156. - 32., [226., 1106.]), [133., 301.]);
        assert_eq!(shared_out(1340., [226., 1106.]), [228., 1112.]);
    }
}
