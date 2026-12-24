// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixEditTemplateDialog.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixTemplateEditorBase.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixTemplateEditorBaseContent.kt
// - java/java-impl/src/com/intellij/codeInsight/template/postfix/templates/editable/JavaPostfixTemplateEditor.java

//! The dialog that adds or edits a template: its key, and for one of the user's what it applies to and its text.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, Focusable, IntoElement, ParentElement, Pixels, Point, Render, SharedString, Size, Styled,
    Window, canvas, div, px, size,
};
use jolt_editor::postfix::{Body, Condition};
use jolt_editor::{Document, Editor, EditorKind};
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::colored_text::{ColoredCell, Fragment, TEXT_BORDER};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::form::{BorderedField, FIELD_INSETS, Outline, field_height, text_at};
use jolt_ui::jb_list::{JbList, ListSelectionChanged, selection_foreground};
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
use jolt_ui::popup_menu::{ActionTexts, ContextMenu};
use jolt_ui::status_text::NOTHING_TO_SHOW;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::toolbar_decorator::{DecoratorButton, ToolbarDecorator};
use jolt_ui::validation_popup::ValidationTooltip;
use jolt_ui::{ActiveTheme, FontMetrics};

use crate::pages::editor_general::field;
use crate::text::message;

const BUNDLE: &str = "messages.CodeInsightBundle";
const TOPMOST: &str = "checkbox.apply.to.the.&topmost.expression";

/// `FormBuilder`'s gaps: after the label (`UIUtil.DEFAULT_HGAP`), and over the editor (`UIUtil.DEFAULT_VGAP`).
const LABEL_GAP: f32 = 10.;
const EDITOR_GAP: f32 = 4.;
/// A text field's least width.
const MIN_FIELD: f32 = 49.;
/// The empty panel of a template of which only the key can change (`DefaultPostfixTemplateEditor`'s `JPanel`).
const NO_EDITOR: f32 = 10.;
/// The UI DSL's gaps: between rows, and beside what is in them (a check box's border is in its).
const ROW_GAP: f32 = 6.;
const SIDE: f32 = 4.;
/// Between a check box's border and the row after it, or the row before it.
const CHECKBOX_GAP: f32 = 8.;
/// The gap under the panel's last row, which is a comment.
const BOTTOM_GAP: f32 = 8.;
/// `setVisibleRowCount(5)`.
const VISIBLE_TYPES: usize = 5;
/// The template's text before it is laid out: six lines (`TemplateEditorUtil.createEditor`), with a border.
const TEXT_LINES: f32 = 6.;
const BORDER: f32 = 1.;
/// The popup's item that asks for a class.
const ENTER_CLASS: &str = "class";

/// What a template of the user's does, as it is edited.
struct BodyForm {
    types: Rc<RefCell<Vec<Condition>>>,
    list: Entity<JbList>,
    topmost: bool,
    editor: Entity<Editor>,
    /// The heights of the types with their toolbar, and of the text, as the dialog opened: a scroll pane keeps its
    /// place when what is in it changes (`JScrollPane.isValidateRoot`).
    heights: [f32; 2],
}

struct TemplateForm {
    group: &'static str,
    key: Entity<TextField>,
    /// None if only the key can change.
    body: Option<BodyForm>,
    menu: ContextMenu,
    /// OK was pressed: from then on the key is checked as it changes.
    validating: bool,
    key_origin: Rc<Cell<Point<Pixels>>>,
    tooltip: ValidationTooltip,
}

/// `StringUtil.isJavaIdentifier`.
fn is_identifier(text: &str) -> bool {
    let is_start = |c: char| c.is_alphabetic() || c == '_' || c == '$';
    text.starts_with(is_start) && text.chars().all(|c| is_start(c) || c.is_alphanumeric())
}

/// What a language calls the types that are asked for by name: `JavaBundle`'s `action.text.enter.class.name`,
/// `dialog.title.choose.class` and `label.enter.fully.qualified.class.name`.
fn class_texts(group: &str) -> [&'static str; 3] {
    match group {
        "rust" | "go" | "c" => ["enter type name…", "Choose Type", "Enter type name"],
        _ => ["enter class name…", "Choose Class", "Enter fully qualified class name"],
    }
}

fn metrics(cx: &App) -> FontMetrics {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx)
}

fn width(text: &str, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    f32::from(java_string_width(text, &jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window))
}

/// `textListCellRenderer`; the selection's focus is none in a row that isn't selected.
fn type_cell(types: &[Condition], row: usize, selection: Option<bool>, height: f32, cx: &App) -> Option<ColoredCell> {
    let theme = cx.theme();
    let color = selection.map_or_else(|| theme.color_or("List.foreground", 0xDFE1E5), |focused| selection_foreground(theme, focused));
    // `PatchedSimpleColoredComponent` has no border around its text.
    let side = JbList::panel_text_x(cx) - TEXT_BORDER;
    Some(ColoredCell::new(height).ipad(side, side).append(Fragment::new(types.get(row)?.presentable_name(), color)))
}

impl BodyForm {
    fn new(group: &'static str, body: Body, window: &mut Window, cx: &mut Context<TemplateForm>) -> Self {
        let count = body.conditions.len();
        let types = Rc::new(RefCell::new(body.conditions));
        let row_height = ColoredCell::preferred_height(cx);
        let list = cx.new(|cx| {
            let (rows, widths) = (types.clone(), types.clone());
            let renderer = move |row: usize, selected: bool, focused: bool, _: &mut Window, cx: &mut App| {
                let height = row_height.max(f32::from(jolt_ui::current_theme::list::row_height(cx.theme())));
                let cell = type_cell(&rows.borrow(), row, selected.then_some(focused), height, cx);
                cell.map_or_else(jolt_ui::tree::paint_nothing, |cell| jolt_ui::tree::paint_once(cell.into_any_element()))
            };
            let list = JbList::new(count, row_height, renderer, cx);
            let mut list = list.without_border().with_panel_rows().with_visible_rows(VISIBLE_TYPES).empty_text(NOTHING_TO_SHOW);
            list.set_cell_width(move |row, window, cx| {
                type_cell(&widths.borrow(), row, None, row_height, cx).map_or(0., |cell| cell.preferred_width(window, cx))
            });
            list
        });
        cx.subscribe(&list, |_, _, _: &ListSelectionChanged, cx| cx.notify()).detach();
        let editor = cx.new(|cx| {
            let document = Document::of_template(&body.text, Some(group));
            let mut editor = Editor::new(Arc::new(document), window, cx);
            editor.set_kind(EditorKind::Template, cx);
            editor
        });
        let types_height = ToolbarDecorator::preferred_size(size(0., list.read(cx).preferred_viewport_size(0., cx).1)).height;
        let text_height = TEXT_LINES * jolt_editor::Excerpt::line_height(cx) + 2. * BORDER;
        Self { types, list, topmost: body.topmost, editor, heights: [types_height, text_height] }
    }

    fn body(&self, cx: &App) -> Body {
        let mut conditions: Vec<Condition> = Vec::new();
        for condition in self.types.borrow().iter() {
            if !conditions.contains(condition) {
                conditions.push(condition.clone());
            }
        }
        Body { text: self.editor.read(cx).text(), conditions, topmost: self.topmost }
    }

    fn add(&self, condition: Condition, cx: &mut App) {
        self.types.borrow_mut().push(condition);
        let count = self.types.borrow().len();
        self.list.update(cx, |list, cx| {
            let selected = list.selected();
            list.set_rows(count, cx);
            list.select(selected, cx);
        });
    }

    /// `ListUtil.removeSelectedItems`: the row after it is selected, or the last one.
    fn remove(&self, cx: &mut App) {
        let Some(row) = self.list.read(cx).selected() else { return };
        self.types.borrow_mut().remove(row);
        let count = self.types.borrow().len();
        self.list.update(cx, |list, cx| {
            list.set_rows(count, cx);
            list.select(count.checked_sub(1).map(|last| row.min(last)), cx);
        });
    }
}

impl TemplateForm {
    fn new(group: &'static str, key: &str, body: Option<Body>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let key = field(key, cx);
        cx.subscribe(&key, |_, _, _: &TextFieldEvent, cx| cx.notify()).detach();
        cx.on_release(|this, cx| this.tooltip.close(cx)).detach();
        let body = body.map(|body| BodyForm::new(group, body, window, cx));
        Self {
            group,
            key,
            body,
            menu: ContextMenu::default(),
            validating: false,
            key_origin: Default::default(),
            tooltip: ValidationTooltip::default(),
        }
    }

    fn is_valid(&self, cx: &App) -> bool {
        is_identifier(self.key.read(cx).text())
    }

    /// The preferred and the least size.
    fn sizes(&self, window: &Window, cx: &mut App) -> (Size<f32>, Size<f32>) {
        let text = |key: &str, cx: &mut App| message(BUNDLE, key, cx);
        let label = text("label.template.key", cx);
        let key = width(&label, window, cx) + LABEL_GAP + MIN_FIELD;
        let Some(body) = &self.body else {
            let height = field_height(cx) + EDITOR_GAP + NO_EDITOR;
            return (size(key, height), size(key, height));
        };
        let line = metrics(cx).height as f32;
        let topmost = text(TOPMOST, cx);
        let types = SIDE + width(&text("label.applicable.expression.types", cx), window, cx);
        let comment = text("comment.use.expr.variable.to.refer.target.expression", cx);
        let (_, comment_height) = jolt_ui::form_layout::comment(&comment, cx);
        let theme = cx.theme();
        let small = theme.ui_font_size - px(1.);
        let comment = f32::from(java_string_width(&comment, &jolt_ui::fonts::ui_font(&theme.ui_font_family), small, window));
        let (list, _) = body.list.read(cx).preferred_viewport_size(0., cx);
        let least = CheckBox::width(&topmost, window, cx).max(key).max(types);
        let preferred = least.max(SIDE + comment).max(SIDE + ToolbarDecorator::preferred_size(size(list, 0.)).width);
        let rows = field_height(cx) + EDITOR_GAP + 2. * ROW_GAP + line + 2. * CHECKBOX_GAP + checkbox::HEIGHT;
        let rows = rows + ROW_GAP + comment_height + BOTTOM_GAP;
        let list = JbList::scroll_pane_minimum_size();
        let least_types = ToolbarDecorator::minimum_size(size(list.0, list.1)).height;
        (size(preferred, rows + body.heights.iter().sum::<f32>()), size(least, rows + least_types))
    }

    /// `showAddExpressionTypePopup`.
    fn show_types(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let conditions = Condition::of(self.group);
        let item = |(index, condition): (usize, &Condition)| ListItem::new(index.to_string(), condition.presentable_name());
        let entries = conditions.iter().enumerate().map(item).chain([ListItem::new(ENTER_CLASS, class_texts(self.group)[0])]);
        let style = ListStyle { numbering: true, ..Default::default() };
        let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            let condition = id.parse::<usize>().ok().and_then(|index| conditions.get(index)).cloned();
            match (condition, &this.body) {
                (Some(condition), Some(body)) => body.add(condition, cx),
                _ => this.ask_for_class(window, cx),
            }
            cx.notify();
        };
        ContextMenu::show_list_styled(
            self,
            |this| &mut this.menu,
            entries.map(ListEntry::Item).collect(),
            position,
            style,
            choose,
            window,
            cx,
        );
    }

    fn ask_for_class(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let [_, title, label] = class_texts(self.group);
        let this = cx.weak_entity();
        let named = move |name: String, cx: &mut App| {
            let name = name.trim().to_owned();
            this.update(cx, |this, cx| {
                if let Some(body) = this.body.as_ref().filter(|_| !name.is_empty()) {
                    body.add(Condition::Named(name), cx);
                    cx.notify();
                }
            })
            .ok();
        };
        jolt_ui::input_dialog::InputDialogOptions::new(title, label).show(window, named, cx);
    }

    fn render_key(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_wrong = self.validating && !self.is_valid(cx);
        let focused = jolt_ui::popup_window::contains_focus(&self.key.focus_handle(cx), window, cx);
        let error = message(BUNDLE, "message.template.key.must.be.an.identifier", cx);
        let shown = (is_wrong && focused).then(|| (error.to_string(), false));
        self.tooltip.show(shown, self.key_origin.get(), FIELD_INSETS, window, cx);
        let label = message(BUNDLE, "label.template.key", cx);
        let x = width(&label, window, cx) + LABEL_GAP;
        let color = cx.theme().color_or("Label.foreground", 0xD1D3D9);
        // `GridBagLayout` centers the label in its cell.
        let metrics = metrics(cx);
        let baseline = metrics.label_baseline((field_height(cx) as i32 - metrics.height) / 2, metrics.height);
        let label = text_at(label, 0., baseline, cx.theme().ui_font_size, color, cx);
        let (key, origin) = (self.key.clone(), self.key_origin.clone());
        let outline = is_wrong.then_some(Outline::Error);
        let field = jolt_ui::size_aware(move |area, _: &mut Window, _: &mut App| {
            BorderedField::new(key.clone(), f32::from(area.width)).outline(outline).into_any_element()
        });
        let record = canvas(move |bounds, _, _| origin.set(bounds.origin), |_, _, _, _| {}).absolute().size_full();
        let field = div().absolute().left(px(x)).right_0().top_0().bottom_0().child(record).child(field);
        div().relative().flex_none().h(px(field_height(cx))).child(label).child(field)
    }

    /// The list of types, with its toolbar.
    fn render_types(&self, body: &BodyForm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_selected = body.list.read(cx).selected().is_some();
        let this = cx.weak_entity();
        ToolbarDecorator::new("postfix-types", body.list.clone())
            .add_menu(move |bounds, window, cx| {
                let position = bounds.bottom_left();
                this.update(cx, |this, cx| this.show_types(position, window, cx)).ok();
            })
            .button(
                DecoratorButton::Remove,
                is_selected,
                cx.listener(|this, _, _, cx| {
                    if let Some(body) = &this.body {
                        body.remove(cx);
                    }
                    cx.notify();
                }),
            )
    }

    fn render_body(&self, body: &BodyForm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let line = metrics(cx).height;
        let label = message(BUNDLE, "label.applicable.expression.types", cx);
        let topmost = message(BUNDLE, TOPMOST, cx);
        let comment = message(BUNDLE, "comment.use.expr.variable.to.refer.target.expression", cx);
        let theme = cx.theme();
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let border = theme.color_or("Borders.color", 0x26282C);
        let background = jolt_ui::hsla(theme.editor_scheme().default_background());
        let label = text_at(label, SIDE, metrics(cx).label_baseline(ROW_GAP as i32, line), theme.ui_font_size, color, cx);
        let toggle = cx.listener(|this: &mut Self, checked: &bool, _, cx| {
            if let Some(body) = &mut this.body {
                body.topmost = *checked;
            }
            cx.notify();
        });
        let topmost =
            CheckBox::new("postfix-topmost", topmost, body.topmost).on_toggle(move |checked, window, cx| toggle(&checked, window, cx));
        let (comment, comment_height) = jolt_ui::form_layout::comment(&comment, cx);
        let [types_height, text_height] = body.heights;
        let row = |height: f32| div().relative().flex_none().h(px(height));
        let growing = |height: f32| div().relative().flex_grow(1.).flex_shrink(1.).flex_basis(px(height)).min_h_0().ml(px(SIDE));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(row(2. * ROW_GAP + line as f32).child(label))
            .child(growing(types_height).child(self.render_types(body, cx)))
            .child(row(checkbox::HEIGHT + 2. * CHECKBOX_GAP).pt(px(CHECKBOX_GAP)).child(topmost))
            .child(growing(text_height).border_1().border_color(border).bg(background).child(body.editor.clone()))
            .child(row(ROW_GAP + comment_height + BOTTOM_GAP).pt(px(ROW_GAP)).pl(px(SIDE)).child(comment))
    }
}

impl Render for TemplateForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let key = self.render_key(window, cx);
        let body = self.body.as_ref().map(|body| self.render_body(body, cx));
        div().size_full().flex().flex_col().gap(px(EDITOR_GAP)).child(key).children(body).children(self.menu.render(window))
    }
}

/// `PostfixEditTemplateDialog`: edits a template of a language, given with its name, or adds one if it has no key yet; one
/// without a body can only get another key. `done` gets what is made of it.
pub(super) fn show(
    (group, name): (&'static str, &str),
    key: &str,
    body: Option<Body>,
    window: &mut Window,
    done: impl FnOnce(String, Option<Body>, &mut App) + 'static,
    cx: &mut App,
) {
    let (title, of) = if key.is_empty() { ("dialog.title.create.new.template", name) } else { ("dialog.title.edit.template", key) };
    let title = ActionTexts::message(BUNDLE, title, &[of], cx).unwrap_or_default();
    // `getHelpId`: a template that can't be edited has none.
    let help = body.is_some();
    let form = cx.new(|cx| TemplateForm::new(group, key, body, window, cx));
    let (preferred, least) = form.update(cx, |form, cx| form.sizes(window, cx));
    let checked = form.clone();
    let options = DialogOptions {
        title: title.into(),
        content: form.clone().into(),
        content_size: preferred,
        content_min_size: Some(least),
        content_border: true,
        help,
        do_not_ask: None,
        south_additional: None,
        pack: None,
        focus: Some(form.read(cx).key.focus_handle(cx)),
        left_buttons: Vec::new(),
        buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
        error: None,
        before_close: Some(Rc::new(move |result, _, cx| {
            result != DialogResult::Button(1)
                || checked.update(cx, |form, cx| {
                    form.validating = true;
                    cx.notify();
                    form.is_valid(cx)
                })
        })),
    };
    let on_close = move |result, cx: &mut App| {
        if result == DialogResult::Button(1) {
            let form = form.read(cx);
            let (key, body) = (form.key.read(cx).text().to_owned(), form.body.as_ref().map(|body| body.body(cx)));
            done(key, body, cx);
        }
    };
    DialogWrapper::open(options, window, on_close, cx);
}
