// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/structure-view-impl/frontend/src/FileStructurePopup.kt
// - platform/lsp-impl/structureView/src/impl/structureView/LspStructureViewFactory.kt

//! The File Structure popup: what the file declares, as a tree that typing narrows down.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, canvas, div, point,
    px, size,
};
use jolt_lsp::{Client, FileSymbol};
use jolt_settings::AppProperties;
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionTexts, ContextMenu};
use jolt_ui::popup_window::{self, PopupCornerType};
use jolt_ui::speed_search::{Comparator, SpeedSearchHost as _};
use jolt_ui::title_panel::TitlePanel;
use jolt_ui::tree::{Tree, TreeEvent, TreeLayout};
use jolt_ui::window_mouse::{WindowMouse, resize_zones};
use jolt_ui::{ActiveTheme as _, icon};
use jolt_util::machine_path::MachinePathBuf;

use crate::editor_area::EditorArea;
use crate::structure::{EXPANDED_LEVELS, Nodes, cell, expand};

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
/// `new SpeedSearchComparator(false, true, " ()")`.
const COMPARATOR: Comparator = Comparator { separators: " ()", ..Comparator::TREE };

/// What the tree's functions read.
#[derive(Default)]
struct Shared {
    nodes: RefCell<Nodes>,
    /// The symbol the caret is in (`editorSelection`).
    current: Cell<Option<usize>>,
}

pub(crate) struct FileStructurePopup {
    root: MachinePathBuf,
    path: MachinePathBuf,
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

/// Shows what the file at `path` declares, which `client` knows (`ViewStructureAction`). Without one it says that there is no structure
/// (`ViewStructureActionBase.isPopupAvailableFor`: the popup shows for every file).
pub(crate) fn show(
    path: MachinePathBuf,
    client: Option<&Client>,
    area: &Entity<EditorArea>,
    root: MachinePathBuf,
    window: &mut Window,
    cx: &mut App,
) {
    let symbols = client.and_then(|client| client.file_symbols(&path));
    let caret = area.read(cx).cached_editor(&path).map_or(0, |editor| editor.read(cx).caret_offset());
    let frame = window.window_handle();
    let popup = cx.new(|cx| FileStructurePopup::new(path, area.downgrade(), root, frame, cx));
    popup.update(cx, |_, cx| {
        cx.spawn(async move |this, cx| {
            let symbols = match symbols {
                Some(symbols) => symbols.await,
                None => None,
            };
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
    let options = popup_window::resizable_options(window, bounds, display, minimum_size(cx));
    let border = popup_window::default_border(cx);
    let owned = popup_window::Owned::by(window);
    cx.open_window(options, move |window, cx| {
        popup_window::configure(window, PopupCornerType::RoundedWindow, Some(border), cx);
        popup.update(cx, |this, cx| {
            let own = window.window_handle();
            this.window = Some(own);
            // `cancelOnClickOutside`, but for its own menu. Which window is active is known once that settles.
            popup_window::close_on_focus_lost(owned, window, cx, |this, _| this.menu.is_open(), |this, cx| this.close(cx));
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
    fn new(
        path: MachinePathBuf,
        area: WeakEntity<EditorArea>,
        root: MachinePathBuf,
        frame: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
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
        let entries = move || vec![ListEntry::Item(ListItem::new(NARROW_DOWN, label.clone()).toggle(narrows_down()))];
        // `pointUnderneathOfAlignedHorizontally`: the menu's texts start where the icon does.
        let position = jolt_ui::popup_window::underneath(self.settings_bounds.get(), SETTINGS_BORDER, cx);
        let chosen = |this: &mut Self, _: SharedString, _: &mut Window, cx: &mut Context<Self>| {
            AppProperties::set(NARROW_DOWN, (!narrows_down()).into());
            if !this.pattern.is_empty() {
                this.rebuild(cx);
            }
        };
        ContextMenu::show_list(self, |this| &mut this.menu, None, entries(), position, chosen, window, cx);
        ContextMenu::keep_list_for_toggles(self, |this| &mut this.menu, move |_, _, _| entries(), window, cx);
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

impl Focusable for FileStructurePopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

impl Render for FileStructurePopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let title = TitlePanel::new(self.title.clone(), true).active(window.is_window_active() || self.menu.is_open());
        let title = div().flex_none().w_full().h(px(TitlePanel::height(cx))).child(title.render(width, window, cx));
        let this = cx.weak_entity();
        let title = jolt_ui::popup_window::moved_by_title(title, move |_, cx| _ = this.update(cx, |this, cx| this.close(cx)));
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
