// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/LiveTemplatesConfigurable.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/TemplateListPanel.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/LiveTemplateTree.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/TemplateExpandShortcutPanel.kt
// - platform/platform-impl/src/com/intellij/openapi/options/newEditor/SingleSettingEditor.java
// - platform/platform-impl/src/com/intellij/openapi/options/newEditor/ConfigurableEditor.java

//! The Live Templates page: the templates in their groups, the key that expands them, and the selected one's details.

mod contexts;
mod form;
mod model;
mod variables;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Focusable, Global, InteractiveElement as _, IntoElement, ParentElement, Pixels,
    Point, Render, SharedString, Styled, Subscription, Window, div, px, size,
};
use jolt_editor::live_templates::{ExpandKey, LiveTemplate, LiveTemplates};
use jolt_ui::ActiveTheme;
use jolt_ui::checkbox_tree::{CheckPolicy, CheckboxTree, NodesChanged, foreground};
use jolt_ui::colored_text::Fragment;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::form_layout::{Cell, Row};
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
use jolt_ui::popup_menu::{ActionGroups, ActionKeystrokes, ActionShortcuts, ActionTexts, ContextMenu, MenuEntry, MenuItem, present};
use jolt_ui::splitter::Splitter;
use jolt_ui::table::Table;
use jolt_ui::toolbar_decorator::{DecoratorButton, ToolbarDecorator};
use jolt_ui::tree::{CellState, TreeDrop, TreeEvent};

use crate::text::message;
use form::{Changed, TemplateForm};
use model::{ABBREVIATION, Model, Node, PATH_SEPARATOR, Problem};

pub const ID: &str = "editing.templates";

const BUNDLE: &str = "messages.CodeInsightBundle";
const IDE: &str = "messages.IdeBundle";
const LANG: &str = "messages.LangBundle";
const APPLICATION: &str = "messages.ApplicationBundle";

/// The default key's panel (`DialogPanel`), the combo box's row with its gaps.
const NORTH_HEIGHT: f32 = 40.;
/// `new Splitter(true, 0.9f)` and its divider.
const PROPORTION: f32 = 0.9;
const DIVIDER: f32 = 7.;
/// The border over the details (`createEmptyBorder(10, 0, 0, 0)`).
const DETAILS_TOP: f32 = 10.;
/// The boxes in the options of the template that the details are made for before there is one (`MOCK_TEMPLATE`).
const MOCK_BOXES: usize = 2;
/// How long after the selection changes the details show it.
const DETAILS_DELAY: Duration = Duration::from_millis(100);

/// The action whose shortcut the custom key is.
pub const SHORTCUT_ACTION: &str = "ExpandLiveTemplateCustom";
/// The keys that can expand all templates.
const KEYS: [ExpandKey; 4] = [ExpandKey::Space, ExpandKey::Tab, ExpandKey::Enter, ExpandKey::Custom];
const CUSTOM: usize = 3;

/// `TemplateSettings.setLastSelectedTemplate`: the group and key selected last, which isn't kept over a restart.
#[derive(Default)]
struct LastSelected(Option<(String, String)>);

impl Global for LastSelected {}

/// The Keymap page is asked for, at the action that expands a template.
pub struct EditShortcut;

/// How the details are to be updated (`updateTemplateDetails`).
#[derive(Clone, Copy, Default)]
struct Update {
    focus_key: bool,
    reload: bool,
}

/// `TemplateListPanel`.
pub struct LiveTemplatesPage {
    model: Rc<RefCell<Model>>,
    tree: Entity<CheckboxTree<Node>>,
    /// The groups that had their box checked, as each has at first.
    known: HashSet<usize>,
    default_key: Entity<ComboBox>,
    form: Option<Entity<TemplateForm>>,
    /// Whether the details show, rather than that no template is selected.
    shows_form: bool,
    /// The update that the next render does, as only it has the window.
    update: Option<Update>,
    /// Counts the changes of the selection, the last of which updates the details.
    selections: usize,
    menu: ContextMenu,
    /// Where the context menu was asked for, which the next render shows.
    menu_at: Option<Point<Pixels>>,
    width: f32,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditShortcut> for LiveTemplatesPage {}

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let mut hits = vec![message(BUNDLE, "templates.dialog.shortcut.chooser.label", cx)];
    // `TemplateSearchableOptionContributor`.
    for template in &LiveTemplates::get(cx).all {
        hits.extend([&template.key, &template.description, &template.group].map(SharedString::from));
    }
    hits
}

fn action_icon(name: &str) -> SharedString {
    jolt_icons::action_icon(name).unwrap_or_default().into()
}

fn differs_from_bundled(template: &LiveTemplate) -> bool {
    LiveTemplates::bundled_of(template).is_some() && LiveTemplates::is_changed(template)
}

fn fragments(model: &Model, node: &Node, state: &CellState, cx: &App) -> Vec<Fragment> {
    let color = foreground(state, cx);
    // `ColoredTreeCellRenderer.append`.
    let forced = state.selected && state.focused && cx.theme().bool("Component.forceFocusedSelectionForeground", false);
    match node {
        Node::Group(id) => model.group(*id).map(|group| vec![Fragment::bold(group.own_name().to_owned(), color)]).unwrap_or_default(),
        Node::Template(id) => {
            let Some(template) = model.template(*id) else { return Vec::new() };
            // `JBColor.BLUE`.
            let blue = gpui::rgb(if cx.theme().is_dark() { 0x589DF6 } else { 0x0000FF }).into();
            let key = Fragment::new(template.key.clone(), if LiveTemplates::is_changed(template) && !forced { blue } else { color });
            // `JBColor.GRAY`.
            let gray = if forced { color } else { gpui::rgb(0x808080).into() };
            let description = Some(&template.description).filter(|description| !description.is_empty());
            std::iter::once(key).chain(description.map(|text| Fragment::new(format!(" ({text})"), gray))).collect()
        }
    }
}

fn search_text(model: &Model, node: &Node) -> String {
    match node {
        Node::Group(id) => model.group(*id).map(|group| group.name.clone()).unwrap_or_default(),
        Node::Template(id) => {
            let text = |template: &LiveTemplate| {
                [&template.group, &template.key, &template.description, &template.text].map(String::as_str).join(" ")
            };
            model.template(*id).map(text).unwrap_or_default()
        }
    }
}

impl LiveTemplatesPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let model = Rc::new(RefCell::new(Model::default()));
        let (shown, searched) = (model.clone(), model.clone());
        let tree = cx.new(|cx| {
            let policy = CheckPolicy { check_children: true, uncheck_children: true, check_parents: false, uncheck_parents: true };
            let fragments = move |node: &Node, state: &CellState, cx: &App| fragments(&shown.borrow(), node, state, cx);
            CheckboxTree::with_fragments(Vec::new(), policy, fragments, move |node| search_text(&searched.borrow(), node), cx)
        });
        let rows = tree.read(cx).tree().clone();
        rows.update(cx, |rows, _| {
            rows.set_multiple_selection(true);
            rows.set_enter_rows(|_| true);
            rows.set_comparator(jolt_ui::speed_search::Comparator::SUBSTRING);
            rows.set_search_expands(true);
            rows.drag_rows = true;
        });
        let names = Self::key_names(cx);
        let default_key = cx.new(|cx| ComboBox::new(names, 1, cx));
        let subscriptions = vec![
            cx.subscribe(&tree, |this, _, event: &NodesChanged<Node>, cx| {
                for (node, checked) in &event.0 {
                    if let Node::Template(id) = node
                        && let Some(template) = this.model.borrow_mut().template_mut(*id)
                    {
                        template.is_off = !checked;
                    }
                }
                cx.notify();
            }),
            cx.subscribe(&rows, |this, _, event: &TreeEvent<Node>, cx| match event {
                TreeEvent::SelectionChanged(_) => this.selection_changed(cx),
                TreeEvent::Entered(_) => this.focus_key_soon(cx),
                TreeEvent::ContextMenu { position, .. } => {
                    this.menu_at = Some(*position);
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe(&rows, |this, _, event: &TreeDrop<Node>, cx| this.dropped(event.1, cx)),
            cx.subscribe(&default_key, |_, _, _: &ComboBoxEvent, cx| cx.notify()),
        ];
        let mut page = Self {
            model,
            tree,
            known: HashSet::new(),
            default_key,
            form: None,
            shows_form: false,
            update: None,
            selections: 0,
            menu: ContextMenu::default(),
            menu_at: None,
            width: 0.,
            _subscriptions: subscriptions,
        };
        page.reset(cx);
        page
    }

    /// The default keys' names, that of the shortcut with what it is.
    fn key_names(cx: &mut App) -> Vec<SharedString> {
        let mut names: Vec<_> =
            ["space", "tab", "enter"].iter().map(|name| message(BUNDLE, &format!("template.shortcut.{name}"), cx)).collect();
        let shortcut = ActionShortcuts::text(SHORTCUT_ACTION, cx).filter(|text| !text.is_empty());
        names.push(match shortcut {
            Some(shortcut) => message(APPLICATION, "custom.option.with.shortcut", cx).replace("{0}", &shortcut).into(),
            None => message(APPLICATION, "custom.option", cx),
        });
        names
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    fn expands_with(&self, cx: &App) -> ExpandKey {
        KEYS[self.default_key.read(cx).selected()]
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        let templates = LiveTemplates::get(cx);
        self.expands_with(cx) != templates.expands_with || self.model.borrow().is_modified(templates)
    }

    /// Applies the changes, or tells why it can't.
    pub fn apply(&mut self, cx: &mut Context<Self>) -> Result<(), SharedString> {
        if let Some(problem) = self.model.borrow().problem() {
            let text = |key: &str, args: &[&str], cx: &App| ActionTexts::message(LANG, key, args, cx).unwrap_or_default();
            return Err(match &problem {
                Problem::NoKey { group } => text("dialog.message.live.template.with.empty.abbreviation", &[group], cx),
                Problem::NoText { key, group } => text("dialog.message.live.template.with.empty.text", &[key, group], cx),
                Problem::Twice { key, group } => text("dialog.message.duplicate.live.templates.in.group", &[key, group], cx),
            });
        }
        let templates = self.model.borrow().applied(self.expands_with(cx));
        cx.set_global(templates);
        cx.notify();
        Ok(())
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let templates = LiveTemplates::get(cx);
        let expands_with = templates.expands_with;
        self.model.replace(Model::of(templates));
        self.known.clear();
        // The tree is filled anew (`initTemplates`).
        let rows = self.tree.read(cx).tree().clone();
        rows.update(cx, |rows, cx| rows.collapse_all(cx));
        self.rebuild(cx);
        let selected = KEYS.iter().position(|key| *key == expands_with).unwrap_or(1);
        self.default_key.update(cx, |combo, cx| combo.set_selected(selected, cx));
        let last = cx.try_global::<LastSelected>().and_then(|last| last.0.clone());
        let node = last.and_then(|(group, key)| self.model.borrow().find(&group, Some(&key)));
        if let Some(node) = node {
            self.select(&[node], cx);
        }
        self.update = Some(Update { reload: true, ..Default::default() });
        cx.notify();
    }

    /// Selects a template (`editTemplate`), its key ready to be changed.
    pub fn edit(&mut self, group: &str, key: &str, cx: &mut Context<Self>) {
        let node = self.model.borrow().find(group, Some(key));
        if let Some(node) = node {
            self.select(&[node], cx);
            self.focus_key_soon(cx);
        }
    }

    fn focus_key_soon(&mut self, cx: &mut Context<Self>) {
        self.update = Some(Update { focus_key: true, ..self.update.unwrap_or_default() });
        cx.notify();
    }

    /// Shows the groups and templates that there are now.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let model = self.model.borrow();
        let new: Vec<_> = model.groups().iter().map(|group| group.id).filter(|id| !self.known.contains(id)).collect();
        self.known.extend(&new);
        let states: Vec<_> = model.templates().map(|(id, template)| (Node::Template(id), !template.is_off)).collect();
        let states: Vec<_> = states.into_iter().chain(new.into_iter().map(|id| (Node::Group(id), true))).collect();
        let roots = model.roots();
        self.tree.update(cx, |tree, cx| {
            tree.set_roots(roots, cx);
            for (node, checked) in states {
                if tree.is_checked(&node) != checked {
                    tree.set_checked(node, checked, cx);
                }
            }
        });
    }

    fn select(&mut self, nodes: &[Node], cx: &mut Context<Self>) {
        let rows = self.tree.read(cx).tree().clone();
        let nodes = nodes.to_vec();
        rows.update(cx, |rows, cx| match nodes.as_slice() {
            [] => {}
            [node] => rows.reveal_path(*node, cx),
            _ => rows.select_many(nodes, cx),
        });
    }

    fn selection(&self, cx: &App) -> Vec<Node> {
        self.tree.read(cx).tree().read(cx).selection().into_iter().copied().collect()
    }

    fn single(&self, cx: &App) -> Option<Node> {
        match self.selection(cx).as_slice() {
            [node] => Some(*node),
            _ => None,
        }
    }

    /// The selected templates, none if a group is selected too (`getSelectedTemplates`).
    fn selected_templates(&self, cx: &App) -> Vec<usize> {
        let selection = self.selection(cx);
        let template = |node: &Node| if let Node::Template(id) = node { Some(*id) } else { None };
        selection.iter().map(template).collect::<Option<_>>().unwrap_or_default()
    }

    /// The group that can be renamed, with its own name: the only one selected, with no others in it.
    fn renamed_group(&self, cx: &App) -> Option<(usize, String)> {
        let Some(Node::Group(id)) = self.single(cx) else { return None };
        let model = self.model.borrow();
        model.group(id).filter(|group| !group.has_groups()).map(|group| (id, group.own_name().to_owned()))
    }

    fn remember(&self, cx: &mut Context<Self>) {
        let last = match self.single(cx) {
            Some(Node::Template(id)) => self.model.borrow().template(id).map(|template| (template.group.clone(), template.key.clone())),
            _ => None,
        };
        cx.set_global(LastSelected(last));
    }

    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        self.remember(cx);
        if !matches!(self.single(cx), Some(Node::Template(_))) {
            self.show_empty(cx);
        }
        self.selections += 1;
        let selections = self.selections;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DETAILS_DELAY).await;
            this.update(cx, |this, cx| {
                if this.selections == selections {
                    this.update.get_or_insert_default();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn show_empty(&mut self, cx: &mut Context<Self>) {
        self.shows_form = false;
        if let Some(form) = &self.form {
            form.update(cx, |form, cx| form.hide(cx));
        }
    }

    /// `updateTemplateDetails`.
    fn update_details(&mut self, update: Update, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Node::Template(id)) = self.single(cx) else { return self.show_empty(cx) };
        if update.reload || self.form.as_ref().is_none_or(|form| form.read(cx).id != id) {
            if let Some(form) = &self.form {
                form.update(cx, |form, cx| form.hide(cx));
            }
            let (model, default) = (self.model.clone(), self.expands_with(cx));
            let form = cx.new(|cx| TemplateForm::new(model, id, default, window, cx));
            cx.subscribe(&form, |this, _, _: &Changed, cx| {
                this.tree.update(cx, |tree, cx| tree.tree().update(cx, |_, cx| cx.notify()));
                this.remember(cx);
                cx.notify();
            })
            .detach();
            self.form = Some(form);
        }
        self.shows_form = true;
        if update.focus_key
            && let Some(form) = self.form.clone()
        {
            window.defer(cx, move |window, cx| form.update(cx, |form, cx| form.focus_key(window, cx)));
        }
    }

    fn add(&mut self, template: LiveTemplate, cx: &mut Context<Self>) {
        let id = self.model.borrow_mut().add(template);
        self.rebuild(cx);
        self.select(&[Node::Template(id)], cx);
        self.focus_key_soon(cx);
    }

    fn add_template(&mut self, cx: &mut Context<Self>) {
        let group = self.model.borrow().group_for_new(self.single(cx));
        self.add(LiveTemplate::new(&group, ABBREVIATION, "", ""), cx);
    }

    /// `copyRow`.
    fn duplicate(&mut self, cx: &mut Context<Self>) {
        let Some(Node::Template(id)) = self.single(cx) else { return };
        let template = self.model.borrow().template(id).cloned();
        if let Some(template) = template {
            self.add(LiveTemplate { key: ABBREVIATION.to_owned(), ..template }, cx);
        }
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let next = self.model.borrow_mut().remove(&self.selection(cx));
        self.rebuild(cx);
        match next {
            Some(next) => self.select(&[next], cx),
            None => self.selection_changed(cx),
        }
    }

    fn move_templates(&mut self, templates: &[usize], group: &str, cx: &mut Context<Self>) {
        self.model.borrow_mut().move_to(templates, group);
        self.rebuild(cx);
        let nodes: Vec<_> = templates.iter().map(|id| Node::Template(*id)).collect();
        self.select(&nodes, cx);
        self.selection_changed(cx);
        cx.notify();
    }

    /// The names of the selected templates' groups.
    fn groups_of(&self, templates: &[usize]) -> HashSet<String> {
        let model = self.model.borrow();
        templates.iter().filter_map(|id| model.template(*id)).map(|template| template.group.clone()).collect()
    }

    /// The selected templates were dropped on a row, which takes them if it is another group.
    fn dropped(&mut self, target: Node, cx: &mut Context<Self>) {
        let templates = self.selected_templates(cx);
        let Node::Group(group) = target else { return };
        let Some(group) = self.model.borrow().group(group).map(|group| group.name.clone()) else { return };
        if !templates.is_empty() && !self.groups_of(&templates).contains(&group) {
            self.move_templates(&templates, &group, cx);
        }
    }

    /// Whether there are bundled templates that were removed.
    fn has_deleted(cx: &App) -> bool {
        !LiveTemplates::get(cx).stored().1.is_empty()
    }

    /// `TemplateSettings.reset`: the bundled templates as they came, besides the user's own.
    fn restore_deleted(&mut self, cx: &mut Context<Self>) {
        let templates = LiveTemplates::get(cx);
        let own = templates.all.iter().filter(|template| LiveTemplates::bundled_of(template).is_none());
        let all = LiveTemplates::bundled().iter().chain(own).cloned().collect();
        let templates = LiveTemplates { all, expands_with: templates.expands_with };
        cx.set_global(templates);
        self.reset(cx);
    }

    /// Asks for a group's name; `named` is told of it.
    fn ask_for_group(
        &mut self,
        title: &str,
        old: &str,
        comment: Option<SharedString>,
        named: impl FnOnce(&mut Self, &str, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, label) = (message(BUNDLE, title, cx), message(BUNDLE, "label.enter.the.new.group.name", cx));
        let (model, was, this) = (self.model.clone(), old.to_owned(), cx.weak_entity());
        // `TemplateGroupInputValidator`.
        let accepts =
            move |name: &str| name.split(PATH_SEPARATOR).all(|part| !part.is_empty()) && (name == was || !model.borrow().is_group(name));
        let done = move |name: String, cx: &mut App| {
            this.update(cx, |this, cx| named(this, &name, cx)).ok();
        };
        jolt_ui::input_dialog::show(title, label, old, comment, accepts, window, done, cx);
    }

    fn add_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let named = |this: &mut Self, name: &str, cx: &mut Context<Self>| {
            let id = this.model.borrow_mut().add_group(name);
            this.rebuild(cx);
            this.select(&[Node::Group(id)], cx);
        };
        let comment = message(BUNDLE, "dialog.message.separate.new.group", cx);
        self.ask_for_group("dialog.title.create.new.group", "", Some(comment), named, window, cx);
    }

    fn rename_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, name)) = self.renamed_group(cx) else { return };
        let named = move |this: &mut Self, name: &str, cx: &mut Context<Self>| {
            this.model.borrow_mut().rename(id, name);
            this.rebuild(cx);
            cx.notify();
        };
        self.ask_for_group("dialog.title.rename", &name, None, named, window, cx);
    }

    /// `addTemplateOrGroup`.
    fn show_add_popup(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entry = |id: &'static str, key: &str, cx: &mut App| ListEntry::Item(ListItem::new(id, message(IDE, key, cx)));
        let entries =
            vec![entry("template", "action.Anonymous.text.live.template", cx), entry("group", "action.Anonymous.text.template.group", cx)];
        let style = ListStyle { numbering: true, ..Default::default() };
        let choose = |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            if id.as_ref() == "group" { this.add_group(window, cx) } else { this.add_template(cx) }
        };
        ContextMenu::show_list_styled(self, |this| &mut this.menu, entries, position, style, choose, window, cx);
    }

    fn can_paste(&self, cx: &App) -> bool {
        self.single(cx).is_some() && jolt_ui::clipboard::read(cx).is_some_and(|text| text.trim().starts_with("<template "))
    }

    fn copy(&self, cx: &mut App) {
        let templates = self.selected_templates(cx);
        let model = self.model.borrow();
        let copied: Vec<_> = templates.iter().filter_map(|id| model.template(*id)).map(LiveTemplate::copied).collect();
        if !copied.is_empty() {
            jolt_ui::clipboard::write(copied.join("\n"), cx);
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = jolt_ui::clipboard::read(cx).filter(|_| self.can_paste(cx)) else { return };
        let group = self.model.borrow().group_for_new(self.single(cx));
        for mut template in LiveTemplate::pasted(&text, &group) {
            while self.model.borrow().has_key(&group, &template.key) {
                template.key.push('1');
            }
            self.add(template, cx);
        }
    }

    /// `installPopup`.
    fn show_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let item = |id: &'static str, key: &str, cx: &mut App| MenuItem::new(id, message(IDE, key, cx));
        let templates = self.selected_templates(cx);
        let mut entries = Vec::new();
        if self.renamed_group(cx).is_some() {
            let mut rename = item("rename", "action.Anonymous.text.rename", cx);
            rename.shortcut = ActionShortcuts::text("RenameElement", cx);
            entries.push(MenuEntry::Item(rename));
        }
        if !templates.is_empty() {
            let old = self.groups_of(&templates);
            let model = self.model.borrow();
            let others = model.groups().iter().filter(|group| group.is_listed && !old.contains(&group.name));
            let mut groups: Vec<_> =
                others.map(|group| MenuEntry::Item(MenuItem::new(format!("to {}", group.id), group.name.clone()))).collect();
            drop(model);
            if !groups.is_empty() {
                groups.push(MenuEntry::Separator);
            }
            groups.push(MenuEntry::Item(item("to", "action.Anonymous.text.new.group", cx)));
            let mut to = MenuItem::new("move", message(BUNDLE, "action.text.move", cx));
            to.submenu = Some(groups);
            entries.push(MenuEntry::Item(to));
        }
        let mut change = item("contexts", "action.Anonymous.text.change.context", cx);
        change.enabled = !templates.is_empty();
        entries.push(MenuEntry::Item(change));
        if templates.iter().filter_map(|id| self.model.borrow().template(*id).cloned()).any(|template| differs_from_bundled(&template)) {
            let text = message(BUNDLE, "action.DumbAware.TemplateListPanel.text.restore.defaults", cx);
            entries.push(MenuEntry::Item(MenuItem::new("restore", text)));
        }
        let can_paste = self.can_paste(cx);
        entries.extend(present(ActionGroups::entries("BasicEditorPopupMenu", cx), &move |item: &mut MenuItem| {
            item.set_enabled(match item.id.as_ref() {
                "$Copy" => !templates.is_empty(),
                "$Paste" => can_paste,
                _ => false,
            });
            true
        }));
        ContextMenu::show(self, |this| &mut this.menu, entries, position, Self::choose, window, cx);
    }

    fn choose(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        match id.as_ref() {
            "rename" => self.rename_group(window, cx),
            "contexts" => self.change_contexts(window, cx),
            "restore" => self.restore_defaults(cx),
            "$Copy" => self.copy(cx),
            "$Paste" => self.paste(cx),
            "to" => {
                let templates = self.selected_templates(cx);
                let named = move |this: &mut Self, name: &str, cx: &mut Context<Self>| this.move_templates(&templates, name, cx);
                self.ask_for_group("dialog.title.move.to.a.new.group", "", None, named, window, cx);
            }
            _ => {
                let group = id.strip_prefix("to ").and_then(|id| id.parse().ok());
                let group = group.and_then(|id| self.model.borrow().group(id).map(|group| group.name.clone()));
                if let Some(group) = group {
                    self.move_templates(&self.selected_templates(cx), &group, cx);
                }
            }
        }
    }

    fn restore_defaults(&mut self, cx: &mut Context<Self>) {
        for id in self.selected_templates(cx) {
            if let Some(template) = self.model.borrow_mut().template_mut(id)
                && let Some(bundled) = LiveTemplates::bundled_of(template)
            {
                *template = bundled.clone();
            }
        }
        self.rebuild(cx);
        self.update = Some(Update { reload: true, focus_key: false });
        cx.notify();
    }

    /// "Change context…": all selected templates apply where the dialog says, whatever they did.
    fn change_contexts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let templates = self.selected_templates(cx);
        let chosen = Rc::new(RefCell::new(LiveTemplate::new("", "", "", "")));
        let changed = chosen.clone();
        let tree =
            contexts::tree(&chosen.borrow(), move |id, enabled, _: &mut App| contexts::set(&mut changed.borrow_mut(), id, enabled), cx);
        let options = DialogOptions {
            title: message(BUNDLE, "dialog.title.change.context.type.for.selected.templates", cx),
            content_size: contexts::preferred_size(&tree, window, cx),
            content_min_size: Some(size(0., 0.)),
            focus: Some(tree.read(cx).tree().focus_handle(cx)),
            content: cx.new(|_| contexts::ContextsPanel(tree)).into(),
            content_border: true,
            help: false,
            do_not_ask: None,
            south_additional: None,
            pack: None,
            left_buttons: Vec::new(),
            buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
            error: None,
            before_close: None,
        };
        let this = cx.weak_entity();
        let on_close = move |result, cx: &mut App| {
            this.update(cx, |this, cx| {
                if result == DialogResult::Button(1) {
                    for id in &templates {
                        if let Some(template) = this.model.borrow_mut().template_mut(*id) {
                            template.contexts = chosen.borrow().contexts.clone();
                        }
                    }
                }
                this.update = Some(Update { reload: true, focus_key: false });
                this.tree.update(cx, |tree, cx| tree.tree().update(cx, |_, cx| cx.notify()));
                cx.notify();
            })
            .ok();
        };
        DialogWrapper::open(options, window, on_close, cx);
    }

    /// The tree's own shortcuts, and those of the actions that it is the provider of.
    fn key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.tree.read(cx).tree().clone();
        if !rows.focus_handle(cx).is_focused(window) {
            return;
        }
        let is = |id: &str| ActionKeystrokes::matches(id, &event.keystroke, cx);
        if is("RenameElement") {
            self.rename_group(window, cx);
        } else if is("$Copy") {
            self.copy(cx);
        } else if is("$Paste") {
            self.paste(cx);
        } else if is("$Delete") && !self.selected_templates(cx).is_empty() {
            self.remove(cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    /// `TemplateExpandShortcutPanel`.
    fn render_default_key(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let combo = self.default_key.read(cx);
        let (width, is_custom) = (combo.preferred_width(window, cx), combo.selected() == CUSTOM);
        let mut cells = vec![Cell::combo(self.default_key.clone(), width)];
        if is_custom {
            let text = message(BUNDLE, "link.change.context", cx);
            let edit = cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.emit(EditShortcut));
            cells.push(Cell::link("template-shortcut", text, edit, window, cx));
        }
        let label = message(BUNDLE, "templates.dialog.shortcut.chooser.label", cx);
        let (form, _, _) = crate::form::layout(vec![Row::labeled(label, cells)], None, window, cx);
        div().relative().flex_none().h(px(NORTH_HEIGHT)).child(form)
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selection = self.selection(cx);
        let is_template = matches!(selection.as_slice(), [Node::Template(_)]);
        let this = cx.weak_entity();
        ToolbarDecorator::new("live-templates", self.tree.clone())
            .add_popup(move |bounds, window, cx| {
                let position = bounds.bottom_left();
                this.update(cx, |this, cx| this.show_add_popup(position, window, cx)).ok();
            })
            .button(DecoratorButton::Remove, !selection.is_empty(), cx.listener(|this, _, _, cx| this.remove(cx)))
            .extra(
                action_icon("AllIcons.Actions.Copy"),
                message(BUNDLE, "action.AnActionButton.Template.list.text.duplicate", cx),
                is_template,
                cx.listener(|this, _, _, cx| this.duplicate(cx)),
            )
            .extra(
                action_icon("AllIcons.Actions.Rollback"),
                message(BUNDLE, "action.AnActionButton.text.restore.deleted.defaults", cx),
                Self::has_deleted(cx),
                cx.listener(|this, _, _, cx| this.restore_deleted(cx)),
            )
    }

    fn details_minimum(&self, cx: &App) -> f32 {
        let form = self.form.as_ref().map_or_else(|| TemplateForm::least_height(MOCK_BOXES, cx), |form| form.read(cx).minimum_height(cx));
        DETAILS_TOP + form
    }

    fn render_details(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(form) = self.form.as_ref().filter(|_| self.shows_form) {
            form.update(cx, |form, _| form.width = self.width);
            return form.clone().into_any_element();
        }
        let is_several = self.selection(cx).len() > 1;
        let key = if is_several { "multiple.live.templates.are.selected" } else { "no.live.templates.are.selected" };
        let text = message(BUNDLE, &format!("templates.list.{key}"), cx);
        let theme = cx.theme();
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let font_size = theme.ui_font_size;
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, font_size, gpui::FontWeight::NORMAL, cx);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        jolt_ui::size_aware(move |area, window: &mut Window, cx: &mut App| {
            let width = f32::from(jolt_ui::text_metrics::java_string_width(&text, &font, font_size, window));
            let x = ((f32::from(area.width) - width) / 2.).floor();
            let baseline = metrics.label_baseline(0, f32::from(area.height) as i32);
            jolt_ui::form::text_at(text.clone(), x, baseline, font_size, color, cx).into_any_element()
        })
        .into_any_element()
    }
}

impl Focusable for LiveTemplatesPage {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        match self.form.as_ref().filter(|_| self.shows_form) {
            Some(form) => form.read(cx).key_field().focus_handle(cx),
            None => self.tree.read(cx).tree().focus_handle(cx),
        }
    }
}

impl Render for LiveTemplatesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(update) = self.update.take() {
            self.update_details(update, window, cx);
        }
        if let Some(position) = self.menu_at.take() {
            self.show_menu(position, window, cx);
        }
        let details = self.render_details(cx);
        let details = div().size_full().pt(px(DETAILS_TOP)).child(div().relative().size_full().child(details));
        let least = ToolbarDecorator::minimum_size(Table::scroll_pane_minimum_size()).height;
        let north = self.render_default_key(window, cx);
        let tree = self.render_tree(cx);
        let splitter = Splitter::new("live-templates-splitter", true, PROPORTION, tree, details)
            .divider(DIVIDER, div())
            .minimum_sizes(least, self.details_minimum(cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::key))
            .child(north)
            .child(div().flex_1().min_h_0().child(splitter))
            .children(self.menu.render(window))
    }
}

/// The viewport's height before the tree is laid out (`JBViewport.getPreferredScrollableViewportSize`): `JTree`'s
/// `visibleRowCount`, and half a row more.
const VISIBLE_ROWS: f32 = 20.;
const EXTRA_ROWS: f32 = 0.5;

impl LiveTemplatesPage {
    /// The page's preferred and least size (`TemplateListPanel`).
    fn sizes(&self, window: &mut Window, cx: &mut Context<Self>) -> (gpui::Size<f32>, gpui::Size<f32>) {
        let id = match self.single(cx) {
            Some(Node::Template(id)) => id,
            _ => usize::MAX,
        };
        let (model, default) = (self.model.clone(), self.expands_with(cx));
        let form = cx.new(|cx| TemplateForm::new(model, id, default, window, cx));
        let ((width, least_width), form_height) = form.update(cx, |form, cx| (form.widths(window, cx), form.minimum_height(cx)));
        let tree = self.tree.read(cx).preferred_size(window, cx).width;
        let layout = self.tree.read(cx).tree().read(cx).layout();
        let rows = layout.inset_top + layout.row_height * (VISIBLE_ROWS + EXTRA_ROWS) + layout.inset_bottom;
        let table = ToolbarDecorator::preferred_size(size(tree + f32::from(jolt_ui::scrollbar::THICKNESS), rows));
        let least_table = ToolbarDecorator::minimum_size(Table::scroll_pane_minimum_size());
        let rest = NORTH_HEIGHT + DIVIDER + DETAILS_TOP + form_height;
        (size(width.max(table.width), rest + table.height), size(least_width.max(least_table.width), rest + least_table.height))
    }
}

/// "Edit live template settings": the page in a dialog of its own (`ShowSettingsUtil.editConfigurable`), with the
/// template selected.
pub fn edit_live_template(template: &LiveTemplate, window: &mut Window, cx: &mut App) {
    let page = cx.new(LiveTemplatesPage::new);
    page.update(cx, |page, cx| page.edit(&template.group, &template.key, cx));
    let (preferred, least) = page.update(cx, |page, cx| page.sizes(window, cx));
    let content = cx.new(|cx| PageContent::new(page.clone(), cx));
    let around = |page: gpui::Size<f32>| crate::dialog::page_size(page) + size(0., SOUTH_LINE);
    let options = DialogOptions {
        title: message(IDE, "action.Anonymous.text.live.templates", cx),
        content: content.into(),
        content_size: around(preferred),
        content_min_size: Some(around(least)),
        content_border: false,
        help: true,
        do_not_ask: None,
        south_additional: None,
        pack: None,
        focus: None,
        left_buttons: Vec::new(),
        buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
        error: None,
        before_close: Some(Rc::new(move |result, window, cx| {
            if result != DialogResult::Button(1) || !page.read(cx).is_modified(cx) {
                return true;
            }
            match page.update(cx, |page, cx| page.apply(cx)) {
                Ok(()) => {
                    crate::storage::save(cx);
                    true
                }
                Err(message) => {
                    crate::dialog::show_error(message, window, cx);
                    false
                }
            }
        })),
    };
    DialogWrapper::open(options, window, |_, _| {}, cx);
}

/// The line over the buttons of a dialog in the compact style (`DialogStyle.COMPACT`).
const SOUTH_LINE: f32 = 1.;

/// The page as a dialog's content (`SingleSettingEditor`).
struct PageContent {
    page: Entity<LiveTemplatesPage>,
}

impl PageContent {
    fn new(page: Entity<LiveTemplatesPage>, cx: &mut Context<Self>) -> Self {
        cx.observe(&page, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&page, |_, _, _: &EditShortcut, cx| crate::open_action(SHORTCUT_ACTION, cx)).detach();
        Self { page }
    }
}

impl Render for PageContent {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page.clone();
        let page = jolt_ui::size_aware(move |area, _: &mut Window, cx: &mut App| {
            page.update(cx, |page, _| page.set_width(f32::from(area.width)));
            div().size_full().child(page.clone()).into_any_element()
        });
        let line = cx.theme().color_or("Borders.color", 0x26282C);
        crate::dialog::page_border().size_full().border_b_1().border_color(line).child(page)
    }
}
