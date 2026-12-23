// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/structure-view-impl/frontend/src/FileStructurePopup.kt
// - platform/lsp-impl/structureView/src/impl/structureView/LspStructureViewFactory.kt

//! The File Structure popup: what the file declares, as a tree that typing narrows down.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window,
    canvas, div, point, px, size,
};
use jolt_lsp::{Client, FileSymbol};
use jolt_settings::AppProperties;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionTexts, ContextMenu};
use jolt_ui::popup_window::{self, PopupCornerType};
use jolt_ui::speed_search::{Comparator, SpeedSearchHost as _};
use jolt_ui::title_panel::TitlePanel;
use jolt_ui::tree::{Tree, TreeEvent, TreeLayout, TreeNode};
use jolt_ui::window_mouse::{WindowMouse, resize_zones};
use jolt_ui::{ActiveTheme as _, icon};

use crate::editor_area::EditorArea;

pub(crate) const ACTION: &str = "FileStructurePopup";
/// `NARROW_DOWN_PROPERTY_KEY`.
const NARROW_DOWN: &str = "FileStructurePopup.narrowDown";
/// `dimensionServiceKey`.
const DIMENSION_KEY: &str = "StructurePopup";
/// The content's preferred size, without the title.
const WIDTH: f32 = 540.;
const HEIGHT: f32 = 500.;
/// `JBUI.CurrentTheme.Popup.toolbarHeight`, the top panel's as its checkboxes take one row at most.
const TOOLBAR_HEIGHT: f32 = 28.;
/// The settings label's border, and `AllIcons.General.GearPlain`.
const SETTINGS_BORDER: f32 = 4.;
const SETTINGS_ICON: f32 = 16.;
/// `UIUtil.DEFAULT_HGAP`, before the checkboxes.
const TOOLBAR_LEFT: f32 = 10.;
/// The scroll pane's smallest height.
const TREE_MIN_HEIGHT: f32 = 20.;
/// `StructureUiModel.minimumAutoExpandDepth`: the root, which doesn't show, is the first level.
const EXPANDED_LEVELS: usize = 2;
/// `FontUtil.spaceAndThinSpace`, `PresentationData`'s location prefix.
const LOCATION_PREFIX: &str = " \u{2009}";
/// `new SpeedSearchComparator(false, true, " ()")`.
const COMPARATOR: Comparator = Comparator { separators: " ()", ..Comparator::TREE };

/// A symbol of the file; its number is its place in the list.
struct Node {
    symbol: FileSymbol,
    parent: Option<usize>,
    children: Vec<usize>,
}

/// The file's symbols, each after the one it is in.
#[derive(Default)]
struct Nodes {
    all: Vec<Node>,
    top: Vec<usize>,
}

impl Nodes {
    fn new(symbols: Vec<FileSymbol>) -> Self {
        let mut nodes = Self::default();
        nodes.top = nodes.add(symbols, None);
        nodes
    }

    fn add(&mut self, symbols: Vec<FileSymbol>, parent: Option<usize>) -> Vec<usize> {
        let add = |mut symbol: FileSymbol| {
            let (id, children) = (self.all.len(), std::mem::take(&mut symbol.children));
            self.all.push(Node { symbol, parent, children: Vec::new() });
            self.all[id].children = self.add(children, Some(id));
            id
        };
        symbols.into_iter().map(add).collect()
    }

    /// `findSymbolsAroundOffset`: the innermost symbol around a place.
    fn around(&self, offset: usize) -> Option<usize> {
        let (mut level, mut found) = (&self.top, None);
        let contains = |id: &&usize| {
            let range = &self.all[**id].symbol.range;
            (range.start..=range.end).contains(&offset)
        };
        while let Some(&id) = level.iter().find(contains) {
            (level, found) = (&self.all[id].children, Some(id));
        }
        found
    }

    /// The tree of those that `shows` and all they are in; without it, of all.
    fn tree(&self, ids: &[usize], shows: Option<&dyn Fn(&str) -> bool>) -> Vec<TreeNode<usize>> {
        let node = |&id: &usize| {
            let node = &self.all[id];
            let children = self.tree(&node.children, shows);
            let kept = !children.is_empty() || shows.is_none_or(|shows| shows(&node.symbol.name));
            kept.then(|| if children.is_empty() { TreeNode::leaf(id) } else { TreeNode::branch(id, children) })
        };
        ids.iter().filter_map(node).collect()
    }

    fn ancestors(&self, id: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(id), |&id| self.all[id].parent)
    }

    /// `MyTreeSpeedSearch.findElement`: of the best matches, one in the symbol the caret is in, else one beside that
    /// symbol, else one further inside it, else the first.
    fn pick(&self, best: &[usize], current: Option<usize>) -> usize {
        let parent = |id: usize| self.all[id].parent;
        let find = |test: &dyn Fn(usize) -> bool| best.iter().position(|&id| test(id));
        let near = current.and_then(|current| {
            find(&|id| parent(id) == Some(current))
                .or_else(|| parent(current).and_then(|above| find(&|id| parent(id) == Some(above))))
                .or_else(|| find(&|id| self.ancestors(id).any(|id| id == current)))
        });
        near.unwrap_or(0)
    }
}

/// What the tree's functions read.
#[derive(Default)]
struct Shared {
    nodes: RefCell<Nodes>,
    /// The symbol the caret is in (`editorSelection`).
    current: Cell<Option<usize>>,
}

pub(crate) struct FileStructurePopup {
    root: PathBuf,
    path: PathBuf,
    title: SharedString,
    shared: Rc<Shared>,
    tree: Entity<Tree<usize>>,
    /// The text the tree is narrowed down by.
    pattern: String,
    /// None until the server has answered; whether it had an answer.
    loaded: Option<bool>,
    area: WeakEntity<EditorArea>,
    frame: AnyWindowHandle,
    window: Option<AnyWindowHandle>,
    settings_bounds: Rc<Cell<Bounds<Pixels>>>,
    menu: ContextMenu,
    mouse: Entity<WindowMouse>,
    closed: bool,
    _keys: gpui::Subscription,
}

fn message(bundle: &str, key: &str, cx: &App) -> String {
    ActionTexts::message(bundle, key, &[], cx).unwrap_or_default().to_string()
}

/// `isShouldNarrowDown`.
fn narrows_down() -> bool {
    AppProperties::get(NARROW_DOWN).and_then(|value| value.as_bool()).unwrap_or(true)
}

/// Shows what the file at `path` declares, which `client` knows (`ViewStructureAction`).
pub(crate) fn show(path: PathBuf, client: &Client, area: &Entity<EditorArea>, root: PathBuf, window: &mut Window, cx: &mut App) {
    let (Some(editor), Some(symbols)) = (area.read(cx).cached_editor(&path), client.file_symbols(&path)) else { return };
    let caret = editor.read(cx).caret_offset();
    let frame = window.window_handle();
    let popup = cx.new(|cx| FileStructurePopup::new(path, area.downgrade(), root, frame, cx));
    popup.update(cx, |_, cx| {
        cx.spawn(async move |this, cx| {
            let symbols = symbols.await;
            this.update(cx, |this, cx| this.loaded(symbols, caret, cx)).ok();
        })
        .detach();
    });
    open(popup, window, cx);
}

fn open(popup: Entity<FileStructurePopup>, window: &mut Window, cx: &mut App) {
    let (display, bounds) = match jolt_settings::window_state::restore(&popup.read(cx).root, DIMENSION_KEY, window, cx) {
        Some((display, bounds)) => (Some(display), bounds),
        None => {
            // `showCenteredInCurrentWindow`.
            let size = size(WIDTH, HEIGHT + TitlePanel::height(cx));
            let origin = popup_window::centered(window.bounds(), size, cx);
            (window.display(cx).map(|display| display.id()), Bounds::new(origin, size.map(px)))
        }
    };
    let options = popup_window::resizable_options(bounds, display, minimum_size(cx));
    let border = popup_window::default_border(cx);
    let owned = popup_window::Owned::by(window);
    cx.open_window(options, move |window, cx| {
        popup_window::configure(window, PopupCornerType::RoundedWindow, Some(border), cx);
        popup.update(cx, |this, cx| {
            let own = window.window_handle();
            this.window = Some(own);
            // `cancelOnClickOutside`, but for its own menu. Which window is active is known once that settles.
            cx.observe_window_activation(window, move |_, window, cx| {
                cx.notify();
                if window.is_window_active() {
                    return;
                }
                let _own = &owned;
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    this.update_in(cx, |this, _, cx| {
                        if !this.menu.is_open() && cx.active_window() != Some(own) {
                            this.close(cx);
                        }
                    })
                    .ok();
                })
                .detach();
            })
            .detach();
        });
        let focus = popup.focus_handle(cx);
        window.focus(&focus, cx);
        popup
    })
    .detach();
}

/// What the parts of the popup take at least.
fn minimum_size(cx: &App) -> gpui::Size<f32> {
    let width = TOOLBAR_LEFT + SETTINGS_ICON + 2. * SETTINGS_BORDER;
    size(width, TitlePanel::height(cx) + TOOLBAR_HEIGHT + TREE_MIN_HEIGHT)
}

impl FileStructurePopup {
    fn new(path: PathBuf, area: WeakEntity<EditorArea>, root: PathBuf, frame: AnyWindowHandle, cx: &mut Context<Self>) -> Self {
        let shared: Rc<Shared> = Rc::default();
        let tree = cx.new(|cx| {
            let (nodes, texts, picks) = (shared.clone(), shared.clone(), shared.clone());
            let renderer = move |row: &jolt_ui::tree::TreeRow<usize>, state: jolt_ui::tree::CellState, _: &mut Window, cx: &mut App| {
                let nodes = nodes.nodes.borrow();
                let Some(node) = nodes.all.get(row.id) else { return jolt_ui::tree::paint_nothing() };
                let cell = cell(&node.symbol, state.row_height, cx);
                jolt_ui::tree::paint_element(jolt_ui::speed_search::highlight(cell, 1, state.speed_search.as_deref()))
            };
            let mut tree = Tree::new(TreeLayout::from_theme(cx), renderer, cx);
            let widths = shared.clone();
            tree.set_cell_width(move |row, window, cx| {
                let nodes = widths.nodes.borrow();
                nodes.all.get(row.id).map_or(0., |node| cell(&node.symbol, 0., cx).preferred_width(window, cx))
            });
            tree.set_search_text(move |&id| texts.nodes.borrow().all.get(id).map(|node| node.symbol.name.clone()).unwrap_or_default());
            tree.set_best_match(COMPARATOR, move |best| picks.nodes.borrow().pick(best, picks.current.get()));
            // Of the whole popup, so it covers the title.
            tree.set_search_origin(point(px(0.), px(0.)));
            tree.set_enter_rows(|_| true);
            tree.set_click_opens(true);
            tree.set_empty_text(Some("Loading\u{2026}".into()), cx);
            tree
        });
        cx.subscribe(&tree, |this, _, event: &TreeEvent<usize>, cx| match event {
            TreeEvent::Entered(id) | TreeEvent::Activated(id) => this.navigate(*id, cx),
            _ => {}
        })
        .detach();
        // Typing narrows the tree down (`installUpdater`).
        cx.observe(&tree, |this, tree, cx| {
            let pattern = tree.update(cx, |tree, _| tree.speed_search().text().unwrap_or_default().to_owned());
            if pattern != this.pattern && this.loaded.is_some() {
                this.pattern = pattern;
                this.rebuild(cx);
            }
        })
        .detach();
        let this = cx.weak_entity();
        // The shortcuts registered on the popup come before the keymap's actions.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            this.update(cx, |this, cx| {
                if this.window == Some(window.window_handle()) && this.key(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        Self {
            title: path.file_name().unwrap_or_default().to_string_lossy().into_owned().into(),
            root,
            path,
            shared,
            tree,
            pattern: String::new(),
            loaded: None,
            area,
            frame,
            window: None,
            settings_bounds: Rc::default(),
            menu: ContextMenu::default(),
            mouse: cx.new(|_| WindowMouse::default()),
            closed: false,
            _keys: keys,
        }
    }

    fn loaded(&mut self, symbols: Option<Vec<FileSymbol>>, caret: usize, cx: &mut Context<Self>) {
        self.loaded = Some(symbols.is_some());
        let nodes = Nodes::new(symbols.unwrap_or_default());
        self.shared.current.set(nodes.around(caret));
        self.shared.nodes.replace(nodes);
        self.pattern = self.tree.update(cx, |tree, _| tree.speed_search().text().unwrap_or_default().to_owned());
        self.rebuild(cx);
    }

    /// `rebuildVisibleTree`.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let narrow = narrows_down() && !self.pattern.is_empty();
        let empty = match self.loaded {
            Some(false) => message("messages.LangBundle", "panel.empty.text.no.structure", cx),
            _ if self.pattern.is_empty() => message("messages.LangBundle", "status.text.structure.empty", cx),
            _ => format!("'{}' {}", self.pattern, message("messages.LangBundle", "status.text.structure.empty.not.found", cx)),
        };
        let nodes = self.shared.nodes.borrow();
        let matcher = COMPARATOR.matcher(self.pattern.trim());
        let matches = |name: &str| matcher.matching_fragments(name).is_some();
        let roots = nodes.tree(&nodes.top, narrow.then_some(&matches));
        let mut expanded = Vec::new();
        expand(&roots, if narrow { usize::MAX } else { EXPANDED_LEVELS - 1 }, &mut expanded);
        self.tree.update(cx, |tree, cx| {
            let selected = tree.selected().copied();
            tree.set_roots(roots, cx);
            tree.expand_all_of(expanded, cx);
            tree.set_empty_text(Some(empty.into()), cx);
            // The selected symbol, else the caret's, or what it is in that still shows.
            let shown = |id: usize| nodes.ancestors(id).find(|id| tree.contains(id));
            let select = selected.and_then(shown).or_else(|| self.shared.current.get().and_then(shown));
            match select.or_else(|| tree.rows().first().map(|row| row.id)) {
                Some(id) => tree.reveal_path(id, cx),
                None => tree.select(None, cx),
            }
        });
        drop(nodes);
        // `mySpeedSearch.refreshSelection`.
        self.tree.update(cx, |tree, cx| {
            if let Some(pattern) = tree.speed_search().text().map(str::to_owned) {
                let found = tree.find_element(&pattern, cx);
                tree.update_search_selection(found, cx);
            }
        });
    }

    /// The shortcuts registered on the popup. Returns whether `stroke` is one.
    fn key(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.is_open() {
            return false;
        }
        let searches = self.tree.update(cx, |tree, _| tree.speed_search().is_active());
        if stroke.key == "escape" && !stroke.modifiers.modified() && !searches {
            self.close(cx);
        } else if ActionKeystrokes::matches("EditSource", stroke, cx) {
            if let Some(&id) = self.tree.read(cx).selected() {
                self.navigate(id, cx);
            }
        } else if !searches && ActionKeystrokes::matches("$Paste", stroke, cx) {
            // `EditorPaste`'s shortcut: the clipboard's text is searched for.
            if let Some(text) = jolt_ui::clipboard::item(cx).and_then(|item| item.text()).filter(|text| !text.is_empty()) {
                self.tree.update(cx, |tree, cx| tree.start_search(&text, window, cx));
            }
        } else {
            return false;
        }
        true
    }

    /// `navigateSelectedElement`.
    fn navigate(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(start) = self.shared.nodes.borrow().all.get(id).map(|node| node.symbol.start) else { return };
        self.close(cx);
        let (frame, area, path) = (self.frame, self.area.clone(), self.path.clone());
        cx.defer(move |cx| {
            frame.update(cx, |_, window, cx| area.update(cx, |area, cx| area.navigate_to(path, start, true, window, cx)).ok()).ok();
        });
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        let (Some(window), frame, root) = (self.window.take(), self.frame, self.root.clone()) else { return };
        cx.defer(move |cx| {
            frame
                .update(cx, |_, frame, cx| {
                    window.update(cx, |_, window, cx| jolt_settings::window_state::store(&root, DIMENSION_KEY, window, frame, cx)).ok()
                })
                .ok();
            window.update(cx, |_, window, _| window.remove_window()).ok();
        });
    }

    /// The menu under the settings label (`createSettingsButton`). A server's symbols have no sorters.
    fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = message("messages.IdeBundle", "checkbox.narrow.down.on.typing", cx);
        let label = jolt_ui::mnemonic::without_marker(&jolt_ui::mnemonic::replace_mnemonic_ampersand(&text));
        let item = ListItem::new(NARROW_DOWN, label).toggle(narrows_down());
        // `pointUnderneathOfAlignedHorizontally`: the menu's texts start where the icon does.
        let theme = cx.theme();
        let inner = theme.insets("Popup.Selection.innerInsets", jolt_ui::Insets::new(0, 8, 0, 8));
        let inset = theme.int("Popup.Selection.leftRightInset", 8) as f32 + f32::from(inner.left);
        let label = self.settings_bounds.get();
        let position = point(label.left() + px(SETTINGS_BORDER - inset), label.bottom());
        let chosen = |this: &mut Self, _: SharedString, _: &mut Window, cx: &mut Context<Self>| {
            AppProperties::set(NARROW_DOWN, (!narrows_down()).into());
            if !this.pattern.is_empty() {
                this.rebuild(cx);
            }
        };
        ContextMenu::show_list(self, |this| &mut this.menu, None, vec![ListEntry::Item(item)], position, chosen, window, cx);
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let bounds = self.settings_bounds.clone();
        let settings = div()
            .id("file-structure-settings")
            .relative()
            .h_full()
            .px(px(SETTINGS_BORDER))
            .flex()
            .items_center()
            .child(canvas(move |at, _, _| bounds.set(at), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .child(icon("expui/general/settings.svg").size(px(SETTINGS_ICON)))
            .on_click(cx.listener(|this, _, window, cx| this.show_settings(window, cx)));
        div()
            .flex_none()
            .h(px(TOOLBAR_HEIGHT))
            .flex()
            .justify_end()
            .bg(cx.theme().color_or("Popup.Toolbar.background", 0x2B2D30))
            .child(settings)
    }
}

/// The nodes of the first `levels` that have children.
fn expand(nodes: &[TreeNode<usize>], levels: usize, expanded: &mut Vec<usize>) {
    for node in nodes.iter().filter(|node| levels > 0 && !node.leaf) {
        expanded.push(node.id);
        expand(&node.children, levels - 1, expanded);
    }
}

/// `NodeRenderer` for an `LspDocumentSymbolTreeElement`: its name, then its detail in gray.
fn cell(symbol: &FileSymbol, row_height: f32, cx: &App) -> ColoredCell {
    let theme = cx.theme();
    let gray = jolt_ui::current_theme::window::info_foreground(theme);
    let name = Fragment::new(symbol.name.clone(), jolt_ui::current_theme::tree::foreground(theme)).strikeout(symbol.deprecated);
    let detail = symbol.detail.as_ref().filter(|detail| !detail.is_empty());
    ColoredCell::new(row_height)
        .icon(crate::search_everywhere::symbol_icon(symbol.kind))
        .append(name)
        .append_all(detail.map(|detail| Fragment::new(format!("{LOCATION_PREFIX}{detail}"), gray).strikeout(symbol.deprecated)))
}

impl Focusable for FileStructurePopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

impl Render for FileStructurePopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let title = TitlePanel::new(self.title.clone(), true).active(window.is_window_active() || self.menu.is_open());
        let title = div()
            .id("file-structure-title")
            .flex_none()
            .w_full()
            .h(px(TitlePanel::height(cx)))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(title.render(width, window, cx));
        let toolbar = self.render_toolbar(cx);
        let theme = cx.theme();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.color_or("Popup.background", 0x2B2D30))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
            .child(title)
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_b_1()
                    .border_color(theme.color_chain(&["Popup.Toolbar.borderColor", "Popup.Toolbar.Border.color"], 0x393B40))
                    .child(self.tree.clone()),
            )
            .child(resize_zones(&self.mouse, minimum_size(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolt_lsp::types::SymbolKind;

    fn symbol(name: &str, range: std::ops::Range<usize>, children: Vec<FileSymbol>) -> FileSymbol {
        FileSymbol { name: name.into(), detail: None, kind: SymbolKind::CLASS, deprecated: false, start: range.start, range, children }
    }

    fn nodes() -> Nodes {
        let shape = symbol("Shape", 0..30, vec![symbol("area", 5..10, vec![]), symbol("name", 12..20, vec![])]);
        Nodes::new(vec![shape, symbol("Circle", 31..60, vec![symbol("area", 40..50, vec![])])])
    }

    #[test]
    fn the_innermost_symbol_around_the_caret() {
        let nodes = nodes();
        assert_eq!([0, 7, 10, 11, 45, 70].map(|at| nodes.around(at)), [Some(0), Some(1), Some(1), Some(0), Some(4), None]);
    }

    #[test]
    fn narrowing_keeps_what_the_matches_are_in() {
        let nodes = nodes();
        let tree = nodes.tree(&nodes.top, Some(&|name| name == "name"));
        assert_eq!((tree.len(), tree[0].id, tree[0].children[0].id, tree[0].children.len()), (1, 0, 2, 1));
        assert_eq!(nodes.tree(&nodes.top, None).len(), 2);
    }

    #[test]
    fn the_nearest_of_the_best_matches() {
        let nodes = nodes();
        let best = [1, 4];
        assert_eq!([None, Some(3), Some(4), Some(2)].map(|current| best[nodes.pick(&best, current)]), [1, 4, 4, 1]);
    }
}
