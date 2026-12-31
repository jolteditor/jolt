// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixTemplatesConfigurable.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixTemplatesConfigurableUi.kt
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixTemplatesCheckboxTree.java

//! The Postfix Completion page: the templates of each language, and what the selected one does.

mod description;
mod dialog;
mod model;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, Focusable, InteractiveElement as _, IntoElement, ParentElement, Pixels, Point, Render,
    SharedString, Size, Styled, Subscription, Window, div, point, px, size,
};
use jolt_editor::live_templates::ExpandKey;
use jolt_editor::postfix::{Body, Form, GROUPS, OwnTemplate, PostfixSettings, new_id};
use jolt_ui::balloon::Position;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::checkbox_tree::{CheckPolicy, CheckboxTree, NodesChanged, changed_color, foreground, own_color};
use jolt_ui::colored_text::Fragment;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::form_layout::{Cell, Row};
use jolt_ui::label_balloon::LabelBalloons;
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle, Numbering};
use jolt_ui::popup_menu::{ActionKeystrokes, ContextMenu};
use jolt_ui::splitter::Splitter;
use jolt_ui::table::Table;
use jolt_ui::tool_window_balloon::MessageType;
use jolt_ui::toolbar_decorator::{DecoratorButton, ToolbarDecorator};
use jolt_ui::tree::{CellState, TreeEvent};
use jolt_util::machine_path::MachinePath;

use crate::single_page::SinglePage;
use crate::text::{control_text, message};
use description::DescriptionPanel;
use model::{Model, Node};

pub const ID: &str = "reference.settingsdialog.IDE.editor.postfix.templates";

const BUNDLE: &str = "messages.CodeInsightBundle";

/// The check boxes' borders, which are left of the panel's content.
const LEFT: f32 = 4.;
/// `JBSplitter`'s place, and `dividerWidth = 20`.
const PROPORTION: f32 = 0.5;
const DIVIDER: f32 = 20.;
/// The splitter's least size and the page's (`withMinimumWidth(500)`).
const LEAST_SPLITTER: f32 = 60.;
const LEAST_WIDTH: f32 = 500.;
/// How long after the selection changes the description shows it.
const DESCRIPTION_DELAY: Duration = Duration::from_millis(100);
/// `setFadeoutTime(2500)`.
const BALLOON_TIME: Duration = Duration::from_millis(2500);

/// The keys that expand a template, with their names.
const KEYS: [(ExpandKey, &str); 3] = [(ExpandKey::Tab, "tab"), (ExpandKey::Space, "space"), (ExpandKey::Enter, "enter")];

/// `PostfixTemplatesConfigurable`.
pub struct PostfixTemplatesPage {
    model: Rc<RefCell<Model>>,
    tree: Entity<CheckboxTree<Node>>,
    enabled: bool,
    as_group: bool,
    key: Entity<ComboBox>,
    /// What the page has when nothing is changed.
    saved: PostfixSettings,
    description: Entity<DescriptionPanel>,
    /// Whether the next render updates the description, as only it has the window.
    update: bool,
    /// Counts the changes of the selection, the last of which updates the description.
    selections: usize,
    menu: ContextMenu,
    balloons: LabelBalloons<Self>,
    width: f32,
    _subscriptions: Vec<Subscription>,
}

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let keys = ["postfix.completion.option.enabled", "postfix.completion.option.group.enabled", "postfix.completion.expand"];
    keys.map(|key| message(BUNDLE, key, cx)).to_vec()
}

fn group_name(group: &str) -> &'static str {
    GROUPS.iter().find(|(id, _)| *id == group).map_or("", |(_, name)| name)
}

fn fragments(model: &Model, node: &Node, state: &CellState, cx: &App) -> Vec<Fragment> {
    let color = foreground(state, cx);
    match node {
        Node::Group(group) => vec![Fragment::bold(group_name(group), color)],
        Node::Template(id) => {
            let Some((_, template)) = model.template(*id) else { return Vec::new() };
            let color = if template.stands_out() { own_color(changed_color(cx), state, cx) } else { color };
            let example = Some(&template.form.example).filter(|example| !example.is_empty());
            let example =
                example.map(|text| Fragment::new(format!("  {text}"), own_color(jolt_ui::color_util::gray(), state, cx)).smaller());
            std::iter::once(Fragment::new(template.form.key.to_string(), color)).chain(example).collect()
        }
    }
}

fn search_text(model: &Model, node: &Node) -> String {
    match node {
        Node::Group(group) => group_name(group).to_owned(),
        Node::Template(id) => model.template(*id).map(|(_, template)| template.form.key.to_string()).unwrap_or_default(),
    }
}

impl PostfixTemplatesPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let model = Rc::new(RefCell::new(Model::default()));
        let (shown, searched) = (model.clone(), model.clone());
        let tree = cx.new(|cx| {
            let policy = CheckPolicy::DEFAULT;
            let fragments = move |node: &Node, state: &CellState, cx: &App| fragments(&shown.borrow(), node, state, cx);
            CheckboxTree::with_fragments(Vec::new(), policy, fragments, move |node| search_text(&searched.borrow(), node), cx)
        });
        let rows = tree.read(cx).tree().clone();
        rows.update(cx, |rows, _| rows.set_multiple_selection(true));
        let names = KEYS.map(|(_, name)| message(BUNDLE, &format!("template.shortcut.{name}"), cx)).to_vec();
        let key = cx.new(|cx| ComboBox::new(names, 0, cx));
        let subscriptions = vec![
            cx.subscribe(&tree, |_, _, _: &NodesChanged<Node>, cx| cx.notify()),
            cx.subscribe(&rows, |this, _, event: &TreeEvent<Node>, cx| match event {
                TreeEvent::SelectionChanged(_) => this.selection_changed(cx),
                TreeEvent::Activated(Node::Template(_)) => this.edit_soon(cx),
                TreeEvent::Activated(group) => {
                    let group = *group;
                    this.tree.read(cx).tree().clone().update(cx, |rows, cx| rows.toggle(&group, cx));
                }
                _ => {}
            }),
            cx.subscribe(&key, |_, _, _: &ComboBoxEvent, cx| cx.notify()),
        ];
        let mut page = Self {
            model,
            tree,
            enabled: true,
            as_group: true,
            key,
            saved: PostfixSettings::default(),
            description: cx.new(|_| DescriptionPanel::default()),
            update: true,
            selections: 0,
            menu: ContextMenu::default(),
            balloons: LabelBalloons::new(|this: &mut Self| &mut this.balloons),
            width: 0.,
            _subscriptions: subscriptions,
        };
        page.reset(cx);
        page
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    /// The settings as the page has them.
    fn settings(&self, cx: &App) -> PostfixSettings {
        let (model, tree) = (self.model.borrow(), self.tree.read(cx));
        let is_off = |id: &usize| !tree.is_checked(&Node::Template(*id));
        let disabled: BTreeSet<_> = model
            .templates()
            .filter(|(_, id, _)| is_off(id))
            .map(|(group, _, template)| (group.to_owned(), template.form.id.to_string()))
            .collect();
        PostfixSettings {
            enabled: self.enabled,
            in_completion: self.saved.in_completion,
            as_group: self.as_group,
            expands_with: KEYS[self.key.read(cx).selected()].0,
            disabled,
            own: model.own(),
        }
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.settings(cx) != self.saved
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        self.saved = self.settings(cx);
        cx.set_global(self.saved.clone());
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let settings = PostfixSettings::get(cx);
        self.model.replace(Model::of(&settings));
        let is_on = |(group, id, template): (&'static str, usize, &model::Template)| (id, settings.is_on(group, &template.form.id));
        let states: Vec<_> = self.model.borrow().templates().map(is_on).collect();
        self.rebuild(cx);
        self.tree.update(cx, |tree, cx| {
            for (id, is_on) in states {
                tree.set_checked(Node::Template(id), is_on, cx);
            }
            for (group, _) in GROUPS {
                tree.set_checked(Node::Group(group), true, cx);
            }
            tree.tree().update(cx, |rows, cx| rows.expand_all(cx));
        });
        (self.enabled, self.as_group) = (settings.enabled, settings.as_group);
        let selected = KEYS.iter().position(|(key, _)| *key == settings.expands_with).unwrap_or(0);
        self.key.update(cx, |combo, cx| combo.set_selected(selected, cx));
        self.saved.in_completion = settings.in_completion;
        self.saved = self.settings(cx);
        self.update = true;
        self.update_enabled(cx);
        cx.notify();
    }

    /// `updateComponents`.
    fn update_enabled(&mut self, cx: &mut Context<Self>) {
        let enabled = self.enabled;
        self.key.update(cx, |combo, cx| combo.set_enabled(enabled, cx));
        self.tree.update(cx, |tree, cx| tree.set_enabled(enabled, cx));
    }

    /// Selects a template of a group (`selectTemplate`).
    pub fn select_template(&mut self, group: &str, key: &str, cx: &mut Context<Self>) {
        let node = self.model.borrow().find(group, key).map(Node::Template);
        if let Some(node) = node {
            self.select(node, cx);
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let roots = self.model.borrow().roots();
        self.tree.update(cx, |tree, cx| tree.set_roots(roots, cx));
    }

    fn select(&mut self, node: Node, cx: &mut Context<Self>) {
        let rows = self.tree.read(cx).tree().clone();
        rows.update(cx, |rows, cx| rows.reveal_path(node, cx));
    }

    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        self.selections += 1;
        let selections = self.selections;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DESCRIPTION_DELAY).await;
            this.update(cx, |this, cx| {
                if this.selections == selections {
                    this.update = true;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn selection(&self, cx: &App) -> Vec<Node> {
        self.tree.read(cx).tree().read(cx).selection().into_iter().copied().collect()
    }

    /// `canEditSelectedTemplate`: the only selected template, if it can be edited.
    fn editable(&self, cx: &App) -> Option<(usize, &'static str, Rc<Form>)> {
        let selection = self.selection(cx);
        let [Node::Template(id)] = selection.as_slice() else { return None };
        let model = self.model.borrow();
        let (group, template) = model.template(*id)?;
        template.form.is_editable().then(|| (*id, group, template.form.clone()))
    }

    /// The selected templates that are the user's, or changed.
    fn removable(&self, cx: &App) -> Vec<usize> {
        let model = self.model.borrow();
        let id = |node: &Node| if let Node::Template(id) = node { Some(*id) } else { None };
        let is_own = |id: &usize| model.template(*id).is_some_and(|(_, template)| template.own.is_some());
        self.selection(cx).iter().filter_map(id).filter(is_own).collect()
    }

    fn body(&self, id: usize) -> Option<Body> {
        self.model.borrow().template(id)?.1.own.as_ref()?.body.clone()
    }

    fn edit_soon(&mut self, cx: &mut Context<Self>) {
        let this = cx.entity();
        cx.defer(move |cx| {
            cx.with_window(this.entity_id(), |window, cx| this.update(cx, |this, cx| this.edit(window, cx)));
        });
    }

    /// `editTemplate`.
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, group, form)) = self.editable(cx).filter(|_| self.enabled) else { return };
        let this = cx.weak_entity();
        let done = move |key: String, body: Option<Body>, cx: &mut App| {
            this.update(cx, |this, cx| {
                let own = OwnTemplate { group: group.to_owned(), id: form.id.to_string(), key, body };
                this.model.borrow_mut().change(id, own);
                this.tree.update(cx, |tree, cx| tree.tree().update(cx, |_, cx| cx.notify()));
                this.selection_changed(cx);
            })
            .ok();
        };
        let key = self.model.borrow().template(id).map(|(_, template)| template.form.key.to_string()).unwrap_or_default();
        dialog::show((group, group_name(group)), &key, self.body(id), window, done, cx);
    }

    /// Adds a template with what the dialog has, which starts with those of another.
    fn add(&mut self, group: &'static str, from: Option<(usize, String, Body)>, window: &mut Window, cx: &mut Context<Self>) {
        let (after, key, body) = match from {
            Some((id, key, body)) => (Some(id), key, body),
            None => (None, String::new(), Body { text: String::new(), conditions: Vec::new(), topmost: false }),
        };
        let this = cx.weak_entity();
        let done = move |key: String, body: Option<Body>, cx: &mut App| {
            this.update(cx, |this, cx| {
                let id = new_id(&key, |id| this.model.borrow().is_taken(group, id));
                let added = this.model.borrow_mut().add(OwnTemplate { group: group.to_owned(), id, key, body }, after);
                let Some(node) = added.map(Node::Template) else { return };
                this.rebuild(cx);
                this.tree.update(cx, |tree, cx| tree.set_checked(node, true, cx));
                this.select(node, cx);
                cx.notify();
            })
            .ok();
        };
        dialog::show((group, group_name(group)), &key, Some(body), window, done, cx);
    }

    /// `addTemplate`: asks for the language first.
    fn show_add_popup(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = GROUPS.map(|(group, name)| ListEntry::Item(ListItem::new(group, name))).to_vec();
        let style = ListStyle { numbering: Numbering::Digits, ..ListStyle::actions() };
        let choose = |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            if let Some((group, _)) = GROUPS.iter().find(|(group, _)| *group == id.as_ref()) {
                this.add(group, None, window, cx);
            }
        };
        ContextMenu::show_list_styled(self, |this| &mut this.menu, entries, position, style, choose, window, cx);
    }

    /// `duplicateSelectedTemplate`.
    fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, group, form)) = self.editable(cx).filter(|_| self.enabled) else { return };
        if let Some(body) = self.body(id) {
            return self.add(group, Some((id, form.key.to_string(), body)), window, cx);
        }
        // `showCannotDuplicateTemplateBalloon`.
        let Some(row) = self.tree.read(cx).row_bounds(&Node::Template(id), window, cx) else { return };
        let at = point(row.left() + px((f32::from(row.size.width) / 2.).floor()), row.bottom());
        let text = message(BUNDLE, "message.postfix.template.cannot.be.duplicated", cx);
        self.balloons.show_message(MessageType::Info, text, at, Position::Below, BALLOON_TIME, window, cx);
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let ids = self.removable(cx);
        let next = self.model.borrow_mut().remove(&ids);
        self.rebuild(cx);
        if let Some(next) = next {
            self.select(next, cx);
        }
        self.selection_changed(cx);
    }

    fn key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.tree.read(cx).tree().clone();
        if rows.focus_handle(cx).is_focused(window) && ActionKeystrokes::matches("EditorDuplicate", &event.keystroke, cx) {
            self.duplicate(window, cx);
            cx.stop_propagation();
        }
    }

    /// The options over the templates, and their height.
    fn render_options(&self, window: &mut Window, cx: &mut Context<Self>) -> (gpui::AnyElement, f32) {
        let option = |key: &'static str, checked: bool, enabled: bool, of: fn(&mut Self) -> &mut bool, cx: &mut Context<Self>| {
            let text = control_text(BUNDLE, key, cx);
            let toggle = cx.listener(move |this: &mut Self, checked: &bool, _, cx| {
                *of(this) = *checked;
                this.update_enabled(cx);
                cx.notify();
            });
            let width = CheckBox::width(&text, window, cx);
            let check = CheckBox::new(key, text.clone(), checked).enabled(enabled);
            let check = check.on_toggle(move |checked, window, cx| toggle(&checked, window, cx));
            Row::new(vec![Cell::checkbox(check, width).searchable(text)])
        };
        let rows = vec![
            option("postfix.completion.option.enabled", self.enabled, true, |this| &mut this.enabled, cx),
            option("postfix.completion.option.group.enabled", self.as_group, self.enabled, |this| &mut this.as_group, cx).indent(1),
            Row::labeled(message(BUNDLE, "postfix.completion.expand", cx), {
                let width = self.key.read(cx).preferred_width(window, cx);
                let items = crate::pages::appearance::items(&self.key, cx);
                vec![Cell::combo(self.key.clone(), width).searchable_items(items)]
            }),
        ];
        let (form, _, height) = crate::form::layout(rows, None, window, cx);
        (form, height)
    }

    /// `createCheckboxTreeDecorator`. A disabled tree disables the buttons.
    fn render_tree(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let can_edit = self.enabled && self.editable(cx).is_some();
        let can_remove = self.enabled && !self.removable(cx).is_empty();
        let this = cx.weak_entity();
        ToolbarDecorator::new("postfix-templates", &self.tree, cx)
            .add_popup(move |bounds, window, cx| {
                let position = bounds.bottom_left();
                this.update(cx, |this, cx| this.show_add_popup(position, window, cx)).ok();
            })
            .add_enabled(self.enabled)
            .button(DecoratorButton::Remove, can_remove, cx.listener(|this, _, _, cx| this.remove(cx)))
            .button(DecoratorButton::Edit, can_edit, cx.listener(|this, _, window, cx| this.edit(window, cx)))
            .extra(
                jolt_icons::action_icon("AllIcons.Actions.Copy").unwrap_or_default(),
                message(BUNDLE, "action.AnActionButton.text.duplicate", cx),
                can_edit,
                cx.listener(|this, _, window, cx| this.duplicate(window, cx)),
            )
    }

    /// Shows what the first of the selected rows does, if it is a template.
    fn update_description(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selection(cx).first().copied();
        let description = match selected {
            Some(Node::Template(id)) => {
                let model = self.model.borrow();
                model.template(id).map(|(group, template)| jolt_editor::postfix::description(group, &template.form))
            }
            _ => None,
        };
        self.description.update(cx, |panel, cx| panel.show(description, window, cx));
    }

    /// The page's preferred and least size.
    fn sizes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> (Size<f32>, Size<f32>) {
        self.update_description(window, cx);
        let (_, options) = self.render_options(window, cx);
        let tree = ToolbarDecorator::preferred_size(self.tree.read(cx).pane_size(window, cx));
        let description = self.description.read(cx).preferred_size(cx);
        let width = LEFT + tree.width + DIVIDER + description.width;
        let least = ToolbarDecorator::minimum_size(Table::scroll_pane_minimum_size()).height.max(LEAST_SPLITTER);
        (size(width.max(LEAST_WIDTH), options + tree.height.max(description.height)), size(LEAST_WIDTH, options + least))
    }
}

impl Focusable for PostfixTemplatesPage {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.tree.read(cx).tree().focus_handle(cx)
    }
}

impl Render for PostfixTemplatesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.update) {
            self.update_description(window, cx);
        }
        let (options, height) = self.render_options(window, cx);
        let least_tree = ToolbarDecorator::minimum_size(Table::scroll_pane_minimum_size()).width;
        let splitter = Splitter::new("postfix-templates-splitter", false, PROPORTION, self.render_tree(cx), self.description.clone())
            .divider(DIVIDER, div())
            .minimum_sizes(least_tree, LEAST_SPLITTER);
        let owner = cx.entity();
        div()
            .size_full()
            .pl(px(LEFT))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::key))
            .child(div().relative().flex_none().h(px(height)).child(options))
            .child(div().flex_1().min_h_0().child(splitter))
            .children(self.menu.render(window))
            .children(self.balloons.render(&owner, window, cx))
    }
}

impl SinglePage for PostfixTemplatesPage {
    const HELP: &'static str = "reference.settingsdialog.IDE.editor.postfix.templates";

    fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    fn is_modified(&self, cx: &App) -> bool {
        self.is_modified(cx)
    }

    fn apply(&mut self, cx: &mut Context<Self>) -> Result<(), SharedString> {
        self.apply(cx);
        Ok(())
    }
}

/// "Edit postfix templates settings": the page in a dialog of its own, with the template selected.
pub fn edit_postfix_template(root: &MachinePath, group: &str, form: &Form, window: &mut Window, cx: &mut App) {
    let page = cx.new(PostfixTemplatesPage::new);
    page.update(cx, |page, cx| page.select_template(group, &form.key, cx));
    let (preferred, least) = page.update(cx, |page, cx| page.sizes(window, cx));
    let title = message(BUNDLE, "configurable.PostfixTemplatesConfigurable.display.name", cx);
    crate::single_page::open(root, title, page, preferred, least, window, cx);
}
