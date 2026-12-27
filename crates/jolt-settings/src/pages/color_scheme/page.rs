// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/colors/NewColorAndFontPanel.java
// - platform/platform-impl/src/com/intellij/application/options/colors/OptionsPanelImpl.java
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorOptionsTree.java
// - platform/platform-impl/src/com/intellij/application/options/colors/SimpleEditorPreview.java
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorAndFontOptions.java

//! A page of the color scheme: its options in a tree, the chosen one's colors, and a text that shows them all.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    Window, div, px,
};
use jolt_editor::{Editor, EditorEvent};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::splitter::Splitter;
use jolt_ui::strings::natural_compare;
use jolt_ui::tree::{CellPainter, CellState, Tree, TreeEvent, TreeLayout, TreeNode, TreeRow};
use jolt_ui::{ActiveTheme as _, Theme};
use serde_json::json;

use super::description::{DescriptionEvent, DescriptionPanel, Inherits, Shown, modified_foreground};
use super::model::{ColorSchemesModel, SchemeOption};
use super::{ColorPage, ColorSchemesPanel, PAGES, PagePreview, changes_preview};
use crate::pages::GoToPage;
use crate::storage::AppProperties;
use crate::text::text;

/// `OptionsPanelImpl.SELECTED_COLOR_OPTION_PROPERTY`: the key of the option chosen last.
const SELECTED_OPTION: &str = "selected.color.option.type";
/// `EditorSchemeAttributeDescriptorWithPath.NAME_SEPARATOR`, between the names of groups and options.
const SEPARATOR: &str = "//";
/// What a page shows in its place (`FontUtil.rightArrow`).
const ARROW: &str = "\u{2192}";
/// The gap after the row of the scheme and its separator (`AbstractSchemesPanel.DEFAULT_VGAP`).
const SCHEMES_GAP: f32 = 8.;
/// `JSplitPane` replaced by a `JBSplitter` (`GuiUtils.replaceJSplitPaneWithIDEASplitter`).
const PROPORTION: f32 = 0.5;
/// The page's insets at the sides.
const PAGE_SIDE: f32 = 16.;

/// A node of the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Node {
    /// By its path.
    Group(&'static str),
    /// By its place among the page's options.
    Option(usize),
}

/// `GeneralColorsPage`'s id.
pub const GENERAL_COLORS: &str = "reference.settingsdialog.IDE.editor.colors.com.intellij.openapi.options.colors.pages.GeneralColorsPage";

/// Another option was asked for: one of another page.
pub struct GoToOption {
    pub page: &'static str,
    pub path: &'static str,
}

pub struct ColorSchemePage {
    info: &'static ColorPage,
    model: Entity<ColorSchemesModel>,
    schemes: Entity<ColorSchemesPanel>,
    tree: Entity<Tree<Node>>,
    /// The nodes with a change by the user, in them or below, for the tree's rows.
    changed: Rc<RefCell<HashSet<Node>>>,
    description: Entity<DescriptionPanel>,
    preview: Option<Entity<Editor>>,
    /// Where the preview's caret was.
    caret: usize,
    /// Which choice of a scheme the tree is for.
    choice: usize,
    _subscriptions: Vec<Subscription>,
    _preview: Option<Subscription>,
}

impl EventEmitter<GoToPage> for ColorSchemePage {}
impl EventEmitter<GoToOption> for ColorSchemePage {}

/// The last name of a path.
fn name_of(path: &'static str) -> &'static str {
    path.rsplit_once(SEPARATOR).map_or(path, |(_, name)| name)
}

/// The options in their groups, all in the order of their full names (`fillOptions`).
fn nodes(options: &'static [SchemeOption]) -> Vec<TreeNode<Node>> {
    let mut order: Vec<usize> = (0..options.len()).collect();
    order.sort_by(|a, b| natural_compare(options[*a].path, options[*b].path));
    let mut roots: Vec<TreeNode<Node>> = Vec::new();
    for index in order {
        let path = options[index].path;
        let mut siblings = &mut roots;
        for (end, _) in path.match_indices(SEPARATOR) {
            let group = Node::Group(&path[..end]);
            let at = siblings.iter().position(|node| node.id == group).unwrap_or_else(|| {
                siblings.push(TreeNode::branch(group, Vec::new()));
                siblings.len() - 1
            });
            siblings = &mut siblings[at].children;
        }
        siblings.push(TreeNode::leaf(Node::Option(index)));
    }
    roots
}

impl Node {
    fn name(self, options: &'static [SchemeOption]) -> &'static str {
        match self {
            Self::Group(path) => name_of(path),
            Self::Option(index) => name_of(options[index].path),
        }
    }
}

/// The first node that `name` is in, a group by its name and an option by its full one (`selectOptionByName`).
fn find(nodes: &[TreeNode<Node>], options: &'static [SchemeOption], name: &str) -> Option<Node> {
    nodes.iter().find_map(|node| {
        let own = match node.id {
            Node::Group(path) => name_of(path),
            Node::Option(index) => options[index].path,
        };
        if own.to_lowercase().contains(name) { Some(node.id) } else { find(&node.children, options, name) }
    })
}

/// `MyTreeCellRenderer`.
fn cell(row: &TreeRow<Node>, state: &CellState, options: &'static [SchemeOption], changed: &HashSet<Node>, cx: &App) -> ColoredCell {
    let theme = cx.theme();
    let color = match state.selected {
        true if state.focused => theme.color_chain(&["Tree.selectionForeground", "Tree.foreground", "Label.foreground"], 0xDFE1E5),
        false if changed.contains(&row.id) => modified_foreground(cx),
        _ => jolt_ui::current_theme::tree::foreground(theme),
    };
    let cell = ColoredCell::new(state.row_height).append(Fragment::new(row.id.name(options), color));
    jolt_ui::speed_search::highlight(cell, usize::MAX, state.speed_search.as_deref())
}

/// The option that a key inherits from, and the page that has it (`ColorSettingsPagesImpl.getDescriptor`).
fn inherited_option(option: &SchemeOption) -> Option<(&'static ColorPage, &'static SchemeOption)> {
    let key = option.fallback()?;
    let same_kind = |other: &SchemeOption| std::mem::discriminant(&other.kind) == std::mem::discriminant(&option.kind);
    PAGES.iter().find_map(|page| Some((page, page.options.iter().find(|other| other.key == key && same_kind(other))?)))
}

impl ColorSchemePage {
    pub fn new(info: &'static ColorPage, cx: &mut Context<Self>) -> Self {
        let model = ColorSchemesModel::shared(cx);
        let schemes = cx.new(|cx| ColorSchemesPanel::new(false, cx));
        let changed: Rc<RefCell<HashSet<Node>>> = Rc::default();
        let tree = cx.new(|cx| {
            let (shown, measured) = (changed.clone(), changed.clone());
            let renderer = move |row: &TreeRow<Node>, state: CellState, _: &mut Window, cx: &mut App| -> CellPainter {
                jolt_ui::tree::paint_element(cell(row, &state, info.options, &shown.borrow(), cx))
            };
            let mut tree = Tree::new(TreeLayout::from_theme(cx), renderer, cx);
            tree.set_cell_width(move |row, window, cx| {
                let state = CellState::measuring(row, TreeLayout::from_theme(cx).row_height);
                cell(row, &state, info.options, &measured.borrow(), cx).preferred_width(window, cx)
            });
            tree.set_search_text(|node| node.name(info.options).to_owned());
            tree.set_search_expands(true);
            tree.set_roots(nodes(info.options), cx);
            tree
        });
        // `VcsColorsPageFactory` takes the panel as it is, the others a `CompositeColorDescriptionPanel`.
        let is_composite = matches!(info.preview, PagePreview::Text(..));
        let description = cx.new(|cx| DescriptionPanel::new(is_composite, cx));
        let subscriptions = vec![
            cx.subscribe(&tree, |this, _, event: &TreeEvent<Node>, cx| {
                if let TreeEvent::SelectionChanged(_) = event {
                    this.show_selected(cx);
                }
            }),
            cx.subscribe(&description, Self::description_event),
            cx.observe(&description, |_, _, cx| cx.notify()),
            cx.observe(&model, |this, _, cx| this.scheme_changed(cx)),
            // The keys' own default colors are the theme's.
            cx.observe_global::<Theme>(Self::scheme_changed),
            cx.subscribe(&schemes, |_, _, event: &GoToPage, cx| cx.emit(GoToPage(event.0))),
        ];
        let choice = model.read(cx).choice();
        let mut this = Self {
            info,
            model,
            schemes,
            tree,
            changed,
            description,
            preview: None,
            caret: 0,
            choice,
            _subscriptions: subscriptions,
            _preview: None,
        };
        this.update_changed(cx);
        this.show_selected(cx);
        this
    }

    fn scheme_changed(&mut self, cx: &mut Context<Self>) {
        self.update_changed(cx);
        let choice = self.model.read(cx).choice();
        if self.choice != choice {
            // `updateOptionsList`: the tree is filled again.
            self.choice = choice;
            self.description.update(cx, |description, _| description.forget());
            self.tree.update(cx, |tree, cx| {
                tree.set_expanded_set(HashSet::new(), cx);
                tree.select(None, cx);
            });
        } else {
            self.show_selected(cx);
        }
        if let Some(preview) = &self.preview {
            let scheme = self.model.read(cx).selected().clone();
            let shows = preview.update(cx, |preview, cx| match self.info.preview {
                PagePreview::Text(..) => {
                    preview.set_scheme(scheme, cx);
                    true
                }
                PagePreview::Changes => changes_preview::show_scheme(preview, scheme, cx),
            });
            if !shows {
                self.preview = None;
            }
        }
    }

    /// Finds the nodes that show as changed (`containsModified`).
    fn update_changed(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let (scheme, baseline, dark) = (model.selected(), model.baseline(cx), cx.theme().is_dark());
        let mut changed = HashSet::new();
        for (index, option) in self.info.options.iter().enumerate() {
            if option.value(scheme, dark).differs(&option.value(baseline, dark)) {
                changed.insert(Node::Option(index));
                changed.extend(option.path.match_indices(SEPARATOR).map(|(end, _)| Node::Group(&option.path[..end])));
            }
        }
        self.changed.replace(changed);
        self.tree.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// Shows the option chosen in the tree, at first the one chosen last (`processListValueChanged`).
    fn show_selected(&mut self, cx: &mut Context<Self>) {
        let mut selected = self.tree.read(cx).selected().copied();
        if selected.is_none()
            && let Some(key) = AppProperties::get(SELECTED_OPTION)
            && let Some(index) = self.info.options.iter().position(|option| key == option.key)
        {
            selected = Some(Node::Option(index));
            // Its event shows the same option once more.
            self.tree.update(cx, |tree, cx| tree.select_visible_path(Node::Option(index), cx));
        }
        let shown = match selected {
            Some(Node::Option(index)) => Some(self.shown(&self.info.options[index], cx)),
            _ => None,
        };
        if let Some(Shown { option, .. }) = &shown {
            AppProperties::set(SELECTED_OPTION, json!(option.key));
            if let Some(preview) = &self.preview {
                preview.update(cx, |preview, cx| preview.blink_key(option.key, cx));
            }
        }
        self.description.update(cx, |description, cx| description.show(shown, cx));
        cx.notify();
    }

    /// What the scheme has for an option.
    fn shown(&self, option: &SchemeOption, cx: &App) -> Shown {
        let model = self.model.read(cx);
        let (scheme, dark) = (model.selected(), cx.theme().is_dark());
        let value = option.value(scheme, dark);
        let inherits = option.fallback().map(|key| {
            let found = inherited_option(option);
            Inherits {
                option: found.map_or(key, |(_, option)| option.path).replace(SEPARATOR, ARROW).into(),
                page: found.map(|(page, _)| page.name(cx)),
                attributes: option.inherited(scheme, dark),
            }
        });
        Shown {
            low_contrast: option.low_contrast(&value, scheme),
            baseline: option.value(model.baseline(cx), dark),
            option: *option,
            value,
            inherits,
        }
    }

    fn description_event(&mut self, _: Entity<DescriptionPanel>, event: &DescriptionEvent, cx: &mut Context<Self>) {
        let Some(Node::Option(index)) = self.tree.read(cx).selected().copied() else { return };
        let option = &self.info.options[index];
        match event {
            DescriptionEvent::Changed(value) => {
                self.model.update(cx, |model, cx| model.edit(|scheme| option.set(scheme, value), cx));
            }
            DescriptionEvent::OpenInherited => {
                if let Some((page, option)) = inherited_option(option) {
                    cx.emit(GoToOption { page: page.id, path: option.path });
                }
            }
        }
    }

    /// Chooses the first option that `name` is in (`showOption`).
    pub fn select_option(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.replace(ARROW, SEPARATOR).to_lowercase();
        self.tree.update(cx, |tree, cx| {
            if let Some(node) = Some(name).filter(|name| !name.is_empty()).and_then(|name| find(tree.roots(), self.info.options, &name)) {
                tree.select_visible_path(node, cx);
            }
        });
    }

    /// `selectOptionByType`: chooses the option of what the caret is on in the preview.
    fn select_shown_at_caret(&mut self, preview: Entity<Editor>, cx: &mut Context<Self>) {
        let caret = preview.read(cx).caret_offset();
        if std::mem::replace(&mut self.caret, caret) == caret {
            return;
        }
        let keys = preview.read(cx).sample_keys(caret);
        self.select_key(keys, cx);
    }

    /// Chooses the option of the first of `keys` that has one.
    fn select_key<'a>(&mut self, keys: impl IntoIterator<Item = &'a str>, cx: &mut Context<Self>) {
        let found = keys.into_iter().find_map(|key| self.info.options.iter().position(|option| option.key == key));
        if let Some(node) = found.map(Node::Option)
            && self.tree.read(cx).selected() != Some(&node)
        {
            self.tree.update(cx, |tree, cx| tree.select_visible_path(node, cx));
        }
    }

    fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Editor> {
        if let Some(preview) = &self.preview {
            return preview.clone();
        }
        let scheme = self.model.read(cx).selected().clone();
        let preview = match &self.info.preview {
            PagePreview::Text(sample, customization) => {
                let sample = sample.sample(self.info.options, *customization);
                let preview = cx.new(|cx| Editor::color_sample(sample, scheme, window, cx));
                self._preview = Some(cx.observe(&preview, |this, preview, cx| this.select_shown_at_caret(preview, cx)));
                preview
            }
            PagePreview::Changes => {
                let preview = cx.new(|cx| changes_preview::editor(scheme, window, cx));
                self._preview = Some(cx.subscribe(&preview, |this, _, event: &EditorEvent, cx| {
                    if let EditorEvent::LineStatusPopup { range, .. } = event {
                        this.select_key(changes_preview::key_of(range), cx);
                    }
                }));
                self.preview = Some(preview.clone());
                return preview;
            }
        };
        self.caret = preview.read(cx).caret_offset();
        self.preview = Some(preview.clone());
        let selected = self.tree.read(cx).selected().copied();
        if let Some(Node::Option(index)) = selected {
            preview.update(cx, |preview, cx| preview.blink_key(self.info.options[index].key, cx));
        }
        preview
    }

    /// Its insets with the row of the scheme, which is wider than the options' parts can get.
    pub fn minimum_width(&self, window: &Window, cx: &App) -> f32 {
        self.schemes.read(cx).minimum_width(window, cx) + 2. * PAGE_SIDE
    }

    /// Whether the user changed one of its options in any scheme (`InnerSearchableConfigurable.isModified`).
    pub fn is_modified(&self, cx: &App) -> bool {
        self.model.read(cx).has_changes(self.info.options, cx)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.apply(true, cx));
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, ColorSchemesModel::reset);
    }
}

/// The row to choose a scheme in, over a line (`SchemesPanel`).
pub(super) fn schemes_row(schemes: &Entity<ColorSchemesPanel>, cx: &App) -> gpui::Div {
    div()
        .flex_none()
        .w_full()
        .child(div().h(px(jolt_ui::form::field_height(cx))).child(schemes.clone()))
        .child(jolt_ui::titled_separator::horizontal_separator(cx))
}

impl Render for ColorSchemePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (description, width, least) = self.description.update(cx, |description, cx| description.element(window, cx));
        let options = div().size_full().flex().flex_col().child(schemes_row(&self.schemes, cx).mb(px(SCHEMES_GAP))).child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .child(div().flex_1().min_w_0().h_full().child(jolt_ui::scrollbar::pane_border(self.tree.clone(), window, cx)))
                .child(div().flex_none().w(px(width)).h_full().child(description)),
        );
        let preview = self.preview(window, cx);
        // The separator can shrink to its line (`JSeparator.getMinimumSize`).
        let least = jolt_ui::form::field_height(cx) + 1. + SCHEMES_GAP + least;
        let id = SharedString::from(format!("{}-splitter", self.info.id));
        // The border of an editor outside the editor area (`EditorTablessBorder`).
        let preview = div().size_full().border_1().border_color(cx.theme().color_or("Borders.color", 0x26282C)).child(preview);
        let splitter = Splitter::new(id, true, PROPORTION, options, preview);
        splitter.plain_divider().minimum_sizes(least, 0.)
    }
}

/// The names of a page's options (`processListOptions`).
pub fn search_hits(info: &ColorPage) -> Vec<SharedString> {
    info.options.iter().map(|option| option.path.into()).collect()
}

impl ColorPage {
    pub fn name(&self, cx: &App) -> SharedString {
        text(self.bundle, self.key, &[], cx)
    }
}

#[cfg(test)]
mod tests {
    use super::super::options;
    use super::super::preview::Customization;
    use super::*;

    #[test]
    fn options_are_in_groups_by_name() {
        let tree = nodes(options::LANGUAGE_DEFAULTS);
        let names: Vec<&str> = tree.iter().map(|node| node.id.name(options::LANGUAGE_DEFAULTS)).collect();
        assert_eq!(names[..5], ["Bad character", "Braces and Operators", "Classes", "Comments", "Identifiers"]);
        let comments = &tree[3];
        let children: Vec<&str> = comments.children.iter().map(|node| node.id.name(options::LANGUAGE_DEFAULTS)).collect();
        assert_eq!(children, ["Block comment", "Doc comment", "Line comment"]);
        assert!(!comments.children[1].leaf && comments.children[0].leaf);
    }

    #[test]
    fn an_option_is_found_by_its_name() {
        let options = options::LANGUAGE_DEFAULTS;
        let tree = nodes(options);
        let path = |name: &str| match find(&tree, options, name)? {
            Node::Option(index) => Some(options[index].path),
            Node::Group(path) => Some(path),
        };
        assert_eq!(path("comments//line comment"), Some("Comments//Line comment"));
        assert_eq!(path("comment"), Some("Comments"));
        assert_eq!(path("nothing like it"), None);
    }

    /// Every key that can inherit goes to an option of a page that has it, but for those of the console's colors, whose page
    /// Jolt doesn't have.
    #[test]
    fn inherited_options_have_a_page() {
        let mut without: Vec<&str> = Vec::new();
        let is_console = |option: &SchemeOption| option.fallback().is_some_and(|key| key.starts_with("CONSOLE_"));
        for option in PAGES.iter().flat_map(|page| page.options) {
            if option.fallback().is_some() && !is_console(option) && inherited_option(option).is_none() {
                without.push(option.key);
            }
        }
        without.sort();
        without.dedup();
        assert_eq!(without, [""; 0]);
    }

    /// An option that changes nothing in an editor is worse than none.
    #[test]
    fn options_of_languages_show_in_an_editor() {
        // `JSON.PARAMETER` is for templates, and backgrounds of embedded languages aren't painted yet.
        let without = ["JSON.PARAMETER", "HTML:INJECTED_LANGUAGE_FRAGMENT", "XML:INJECTED_LANGUAGE_FRAGMENT"];
        for page in &PAGES {
            let PagePreview::Text(sample, _) = &page.preview else { continue };
            let made = sample.sample(page.options, Customization::default());
            let Some(file) = &made.file else { continue };
            let mut document = jolt_editor::Document::from_text(&made.text);
            document.set_language(file);
            document.parse(None);
            let spans = document.highlights(0..document.len_chars());
            let of_syntax =
                spans.iter().flat_map(|span| std::iter::once(&span.keys).chain(&span.outer)).flat_map(|keys| keys.iter().copied());
            let of_marks = made.marks.iter().flat_map(|mark| [Some(mark.key), mark.color_key]).flatten();
            let keys: HashSet<&str> = of_syntax.chain(of_marks).chain(without).collect();
            let unused: Vec<_> = page.options.iter().map(|option| option.key).filter(|key| !keys.contains(key)).collect();
            assert!(unused.is_empty(), "{}: {unused:?}", page.key);
        }
    }
}
