// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/VcsStructureChooser.java
// - platform/vcs-impl/src/com/intellij/util/treeWithCheckedNodes/SelectionManager.java
// - platform/vcs-impl/src/com/intellij/util/treeWithCheckedNodes/SelectedState.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/VirtualFileListCellRenderer.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaScrollPaneBorder.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/StructureFilterPopupComponent.java (SelectPathsInTreeAction)
// - platform/platform-impl/src/com/intellij/openapi/fileChooser/ex/FileSystemTreeImpl.java
// - platform/util/ui/src/com/intellij/ui/ClickListener.java
// - platform/platform-api/src/com/intellij/ui/DoubleClickListener.java

//! The Paths filter's Select in Tree… dialog ("Select Paths to Filter by"): the repository's
//! folders and tracked files in a tree, each with a check box; the checked ones become the filter.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    Render, Styled, Window, div, px, size,
};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::tree::{CellState, Tree, TreeLayout, TreeNode, TreeRow};
use jolt_ui::{ActiveTheme, FontMetrics, icon};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::editor_area::Kinds;
use crate::project_files::Reader;
use crate::workers;

/// `MAX_FOLDERS`: how many paths the filter takes.
const MAX_FOLDERS: usize = 100;
/// `panel.setPreferredSize(JBUI.size(400, 300))`.
const PANEL_WIDTH: f32 = 400.;
const PANEL_HEIGHT: f32 = 300.;
/// The selected label's border (`JBUI.Borders.empty(2, 0)`), which takes room even empty.
const LABEL_BORDER_Y: f32 = 2.;
/// The check box's width in a row (`JCheckBox` at the renderer's `BorderLayout.WEST`, as the
/// tree lays its rows out).
const CHECKBOX_WIDTH: f32 = 24.;
/// `ClickListener.EPS`: how far a release may be from its press and still click.
const CLICK_EPS: f32 = 4.;
/// The file renderer's `ipad` (`ColoredListCellRenderer`: 7 at the sides).
const RENDERER_IPAD: f32 = 7.;

/// A path's state (`TreeNodeState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NodeState {
    Selected,
    Clear,
    /// A folder above is selected.
    SelectedAbove,
    /// A path below is selected.
    SelectedBelow,
}

/// `SelectionManager` over relative paths: the checked ones.
#[derive(Default)]
struct Selection {
    selected: BTreeSet<MachinePathBuf>,
}

impl Selection {
    /// `getState`: selected, under a selected folder, above a selected path, or clear.
    fn state(&self, path: &MachinePath) -> NodeState {
        if self.selected.contains(path) {
            NodeState::Selected
        } else if path.ancestors().skip(1).any(|ancestor| self.selected.contains(ancestor)) {
            NodeState::SelectedAbove
        } else if self.selected.iter().any(|selected| selected.starts_with(path) && selected != path) {
            NodeState::SelectedBelow
        } else {
            NodeState::Clear
        }
    }

    /// `canAddSelection`.
    fn can_add(&self) -> bool {
        self.selected.len() < MAX_FOLDERS
    }

    /// `toggleSelection`: a path under a selected folder stays; a clear one is checked while
    /// there is room; a checked one is cleared; checking a folder drops what was checked under it.
    fn toggle(&mut self, path: &MachinePath) {
        match self.state(path) {
            NodeState::SelectedAbove => {}
            NodeState::Clear if !self.can_add() => {}
            NodeState::Selected => {
                self.selected.remove(path);
            }
            NodeState::Clear | NodeState::SelectedBelow => {
                self.selected.retain(|selected| !(selected.starts_with(path) && selected != path));
                self.selected.insert(path.to_path_buf());
            }
        }
    }
}

/// The dialog's content: the tree in its scroll pane, and the label under it.
pub(crate) struct StructureChooser {
    tree: Entity<Tree<MachinePathBuf>>,
    selection: Rc<RefCell<Selection>>,
    dirs: Rc<HashSet<MachinePathBuf>>,
    root: MachinePathBuf,
    /// Where the last press on a check box was (`ClickListener.pressPoint`).
    press: Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>,
}

/// The tree's folders and tracked files (`FileSystemTreeImpl` with the chooser's descriptor: hidden
/// files shown, the IDE's ignored names and Git's ignored and untracked files left out, the root
/// itself not shown), folders first, then by path, case ignored.
fn build_nodes(dir: &MachinePath, files: &ProjectFolders, dirs: &mut HashSet<MachinePathBuf>) -> Vec<TreeNode<MachinePathBuf>> {
    let Some(entries) = files.folders.get(dir) else { return Vec::new() };
    entries
        .iter()
        .map(|(is_dir, path)| {
            if *is_dir {
                dirs.insert(path.clone());
                let nodes = build_nodes(path, files, dirs);
                // A folder with nothing to show has no expand control.
                if nodes.is_empty() { TreeNode::leaf(path.clone()) } else { TreeNode::branch(path.clone(), nodes) }
            } else {
                TreeNode::leaf(path.clone())
            }
        })
        .collect()
}

/// What the tree shows, by the folders' paths from the root.
struct ProjectFolders {
    /// What each has, sorted, and whether that is a folder.
    folders: HashMap<MachinePathBuf, Vec<(bool, MachinePathBuf)>>,
}

impl ProjectFolders {
    async fn read(root: MachinePathBuf, reader: Reader, repository: Option<crate::git::Repository>) -> Self {
        let (tracked, ignored) = match &repository {
            Some(repository) => futures::join!(repository.tracked_files(), repository.ignored_paths()),
            None => (Ok(Vec::new()), Ok(Vec::new())),
        };
        let set = |paths: jolt_git::Result<Vec<MachinePathBuf>>| paths.unwrap_or_default().into_iter().collect::<HashSet<_>>();
        let (tracked, ignored) = (set(tracked), set(ignored));
        let mut folders = HashMap::new();
        let mut level = vec![root.clone()];
        while !level.is_empty() {
            let mut next = Vec::new();
            for (folder, entries) in reader.read_all(std::mem::take(&mut level)).await {
                let mut children: Vec<(bool, MachinePathBuf)> = Vec::new();
                for entry in entries {
                    let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
                    let Ok(relative) = entry.path.strip_prefix(&root) else { continue };
                    let is_dir = entry.is_folder && !entry.is_link;
                    if jolt_worker::is_ignored(&name) || ignored.contains(relative) || !is_dir && !tracked.contains(relative) {
                        continue;
                    }
                    children.push((is_dir, relative.to_owned()));
                    if is_dir {
                        next.push(entry.path.clone());
                    }
                }
                children.sort_by(|(a_dir, a), (b_dir, b)| {
                    b_dir.cmp(a_dir).then_with(|| a.to_string_lossy().to_lowercase().cmp(&b.to_string_lossy().to_lowercase()))
                });
                folders.insert(folder.strip_prefix(&root).unwrap_or(&folder).to_owned(), children);
            }
            level = next;
        }
        Self { folders }
    }
}

impl StructureChooser {
    /// The chooser for the repository at `root`, with the paths `initial` checked.
    fn new(root: &MachinePath, files: &ProjectFolders, initial: Vec<MachinePathBuf>, cx: &mut Context<Self>) -> Self {
        let mut dirs = HashSet::new();
        let nodes = build_nodes(MachinePath::new(""), files, &mut dirs);
        let selection = Rc::new(RefCell::new(Selection::default()));
        // `setSelection`.
        selection.borrow_mut().selected.extend(initial);
        let dirs = Rc::new(dirs);
        let view = cx.entity().downgrade();
        let tree = cx.new(|cx| {
            // The tree's `BORDER` (a line at its top and left) is its insets.
            let layout = TreeLayout { inset_left: 1., inset_right: 0., inset_top: 1., inset_bottom: 0., ..TreeLayout::from_theme(cx) };
            let view = view.clone();
            let renderer = move |row: &TreeRow<MachinePathBuf>, state: CellState, window: &mut Window, cx: &mut App| match view.upgrade() {
                Some(view) => view.read(cx).cell(row, state, view.downgrade(), window, cx),
                None => jolt_ui::tree::paint_nothing(),
            };
            // `setExpandableItemsEnabled(false)`.
            let mut tree = Tree::new(layout, renderer, cx).expandable_items(false);
            let name = |path: &MachinePathBuf| path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            tree.set_cell_width(move |row, window, cx| {
                let cell = ColoredCell::new(0.).ipad(RENDERER_IPAD, RENDERER_IPAD).icon(jolt_ui::icons::nodes::FOLDER);
                CHECKBOX_WIDTH + cell.append(Fragment::new(name(&row.id), gpui::black())).preferred_width(window, cx)
            });
            tree.set_multiple_selection(true);
            // `TreeSpeedSearch` over the file names.
            tree.set_search_text(name);
            tree.set_roots(nodes, cx);
            tree
        });
        Self { tree, selection, dirs, root: root.to_path_buf(), press: Rc::default() }
    }

    /// The checked paths as the filter takes them (`VcsLogFilterObject.fromVirtualFiles`), a
    /// folder's ending with a slash.
    pub(crate) fn values(&self) -> Vec<String> {
        self.selection
            .borrow()
            .selected
            .iter()
            .map(|path| {
                let text = path.to_string_lossy().into_owned();
                if self.dirs.contains(path) { format!("{text}/") } else { text }
            })
            .collect()
    }

    /// `checkEmpty`: OK needs a checked path.
    pub(crate) fn has_selection(&self) -> bool {
        !self.selection.borrow().selected.is_empty()
    }

    fn toggle(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        self.selection.borrow_mut().toggle(path);
        self.tree.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// `MyCheckboxTreeCellRenderer`: the check box (checked unless clear, enabled when clear or
    /// selected), then the file's icon and name (`VirtualFileListCellRenderer`, the file status
    /// ignored).
    fn cell(
        &self,
        row: &TreeRow<MachinePathBuf>,
        state: CellState,
        view: gpui::WeakEntity<Self>,
        _window: &mut Window,
        cx: &App,
    ) -> jolt_ui::tree::CellPainter {
        let node_state = self.selection.borrow().state(&row.id);
        let checked = node_state != NodeState::Clear;
        let enabled = matches!(node_state, NodeState::Clear | NodeState::Selected);
        let checkbox_icon = jolt_ui::checkbox::icon_path(false, checked, enabled, false);
        let is_dir = self.dirs.contains(&row.id);
        let name = row.id.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let file_icon = if is_dir { jolt_ui::icons::nodes::FOLDER } else { crate::project_view::file_icon_for(&self.root.join(&row.id)) };
        // `ColoredListCellRenderer` on the fictive list: its selection foreground (focused) on a
        // selected row, its foreground on others; the file status is ignored.
        let foreground = if state.selected {
            jolt_ui::jb_list::selection_foreground(cx.theme(), true)
        } else {
            cx.theme().color_chain(&["List.foreground", "Label.foreground"], 0xDFE1E5)
        };
        let cell =
            ColoredCell::new(state.row_height).ipad(RENDERER_IPAD, RENDERER_IPAD).icon(file_icon).append(Fragment::new(name, foreground));
        let theme = cx.theme();
        let background = if state.selected {
            jolt_ui::jb_list::selection_background(theme, state.focused && state.lead)
        } else {
            jolt_ui::current_theme::list::background(theme)
        };
        let (path, press, row_height) = (row.id.clone(), self.press.clone(), state.row_height);
        // Read from the chooser here; the painter draws from these alone, as the hint does too.
        std::rc::Rc::new(move |_, _| {
            let (path, view, cell) = (path.clone(), view.clone(), cell.clone());
            div()
                .relative()
                .size_full()
                .child(
                    // `ClickListener`: a release within the check box's bounds (at the row's top left),
                    // less than `EPS` from its press, toggles it, enabled or not; the press still
                    // selects the row. The second click of a double click doesn't: `FileSystemTreeImpl`'s
                    // `DoubleClickListener`, installed first, consumes it (`performEnterAction`).
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(CHECKBOX_WIDTH))
                        .h(px(row_height))
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(((row_height - jolt_ui::checkbox::ICON_SIZE) / 2.).floor()))
                                .child(icon(checkbox_icon.clone()).size(px(jolt_ui::checkbox::ICON_SIZE))),
                        )
                        .on_mouse_down(MouseButton::Left, {
                            let press = press.clone();
                            move |event, _, _| press.set(Some(event.position))
                        })
                        .on_mouse_up(MouseButton::Left, {
                            let press = press.clone();
                            move |event, _, cx| {
                                let near = press.take().is_some_and(|at| {
                                    (at.x - event.position.x).abs() < px(CLICK_EPS) && (at.y - event.position.y).abs() < px(CLICK_EPS)
                                });
                                if near && event.click_count != 2 {
                                    view.update(cx, |this, cx| this.toggle(&path, cx)).ok();
                                }
                            }
                        }),
                )
                // `VirtualFileListCellRenderer` paints its own background, the list's selection (the
                // focused one only for the lead row of a focused tree) or the list's background, and
                // fills the renderer, which the tree stretches to its visible width; so a selected row
                // ends square at the tree's right edge.
                .child(div().absolute().top_0().bottom_0().left(px(CHECKBOX_WIDTH)).right_0().bg(background).child(cell))
                .into_any_element()
        })
    }

    /// The label under the tree: empty, or when no more paths can be checked, why
    /// (`vcs.log.filters.structure.label` around `max.selected.error.message`, the error in red).
    fn label(&self) -> Option<(String, String)> {
        (!self.selection.borrow().can_add())
            .then(|| ("Selected: ".to_owned(), format!("(You have added {MAX_FOLDERS} elements. No more is allowed.)")))
    }

    /// The content's preferred size (`setPreferredSize`).
    pub(crate) fn preferred_size() -> gpui::Size<f32> {
        size(PANEL_WIDTH, PANEL_HEIGHT)
    }

    /// The tree's scroll pane over the message's label, an empty one in its border.
    fn minimum_size() -> gpui::Size<f32> {
        const SCROLL_PANE_BORDER: f32 = 1.;
        const LABEL_BORDER: f32 = 2.;
        let (width, height) = jolt_ui::scrollbar::scroll_pane_minimum_size(SCROLL_PANE_BORDER, false);
        size(width, height + 2. * LABEL_BORDER)
    }
}

impl Render for StructureChooser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let border = theme.color_or("Borders.color", 0x393B40);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let label = self.label();
        // The label's height: its border, and a line once it has text.
        let label_height = 2. * LABEL_BORDER_Y + if label.is_some() { metrics.height as f32 } else { 0. };
        // `DarculaScrollPaneBorder`: `JBColor.border()` in a `drawRect` with the default stroke,
        // over the viewport inset by its width.
        let outline = jolt_ui::java2d::RectOutline::new(window.scale_factor());
        // The panel fills the dialog's center, which starts at its preferred size and follows the
        // dialog as it is resized.
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            // `myTree.addKeyListener`: Space toggles the selected rows.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "space" && event.keystroke.modifiers == Default::default() {
                    let rows: Vec<MachinePathBuf> = this.tree.read(cx).selection().into_iter().cloned().collect();
                    for path in rows {
                        this.selection.borrow_mut().toggle(&path);
                    }
                    this.tree.update(cx, |_, cx| cx.notify());
                    cx.notify();
                    // The press only: the typed space still reaches the tree's speed search, as
                    // Swing delivers it separately (see fork-candidates).
                }
            }))
            .child(
                div()
                    .relative()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(
                        // The viewport inside the border's insets (`DarculaUIUtil.LW`), the tree with
                        // its `SideBorder.TOP | LEFT`.
                        div()
                            .absolute()
                            .left(px(1.))
                            .top(px(1.))
                            .right(px(1.))
                            .bottom(px(1.))
                            .child(div().size_full().child(self.tree.clone()))
                            .child(div().absolute().left_0().top_0().right_0().h(px(1.)).bg(border))
                            .child(div().absolute().left_0().top_0().bottom_0().w(px(1.)).bg(border)),
                    )
                    .children(outline.elements(border)),
            )
            .child(div().relative().flex_none().h(px(label_height)).text_color(theme.color_or("Label.foreground", 0xDFE1E5)).children(
                label.map(|(prefix, error)| {
                    // The `JLabel`'s HTML text in a line of the font's height inside the
                    // border, its baseline at the ascent; `<font color="red">` around the error.
                    div()
                        .absolute()
                        .left_0()
                        .top(metrics.top_for_baseline(LABEL_BORDER_Y as i32 + metrics.ascent))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .flex()
                        .child(prefix)
                        .child(div().text_color(gpui::rgb(0xFF0000)).child(error))
                }),
            ))
    }
}

/// `SelectPathsInTreeAction.actionPerformed`: the dialog with the filter's paths checked; OK sets
/// the filter to the checked paths.
pub(crate) fn show(
    root: &MachinePath,
    initial: Vec<String>,
    window: &mut Window,
    cx: &mut App,
    on_ok: impl FnOnce(Vec<String>, &mut App) + 'static,
) {
    let root = root.to_path_buf();
    let initial: Vec<_> = initial.iter().map(|path| MachinePathBuf::from(path.trim_end_matches('/'))).collect();
    let repository = crate::git::Repository::discover(&root, cx);
    let files = ProjectFolders::read(root.clone(), Reader::new(&root, cx), repository);
    let kinds = Kinds::read(&root, initial.iter().map(|path| root.join(path)).collect(), cx);
    let read = async move { futures::join!(files, kinds) };
    let open = move |(files, kinds): (ProjectFolders, Kinds), window: &mut Window, cx: &mut App| {
        // The filter's paths that are there.
        let initial = initial.into_iter().filter(|path| kinds.exists(&root.join(path))).collect();
        open(root, &files, initial, window, cx, on_ok);
    };
    match workers::in_time(read, cx) {
        Ok(read) => open(read, window, cx),
        Err(later) => window
            .spawn(cx, async move |cx| {
                let read = later.await;
                cx.update(|window, cx| open(read, window, cx)).ok();
            })
            .detach(),
    }
}

fn open(
    root: MachinePathBuf,
    files: &ProjectFolders,
    initial: Vec<MachinePathBuf>,
    window: &mut Window,
    cx: &mut App,
    on_ok: impl FnOnce(Vec<String>, &mut App) + 'static,
) {
    let content = cx.new(|cx| StructureChooser::new(&root, files, initial, cx));
    let read = content.clone();
    let enabled = content.downgrade();
    let focus = content.read(cx).tree.read(cx).focus_handle(cx);
    let options = jolt_ui::dialog::DialogOptions {
        buttons: vec![
            jolt_ui::dialog::DialogButton::new("Cancel"),
            jolt_ui::dialog::DialogButton::default("OK")
                .enabled_when(move |cx| enabled.upgrade().is_some_and(|content| content.read(cx).has_selection())),
        ],
        // `getPreferredFocusedComponent`: the tree.
        focus: Some(focus),
        content_min_size: Some(StructureChooser::minimum_size()),
        place: Some(jolt_settings::window_state::dialog_place(&root, "git4idea.history.wholeTree.VcsStructureChooser", window, cx)),
        ..jolt_ui::dialog::DialogOptions::new("Select Paths to Filter by", content, StructureChooser::preferred_size())
    };
    jolt_ui::dialog::DialogWrapper::open(
        options,
        window,
        move |result, cx| {
            if matches!(result, jolt_ui::dialog::DialogResult::Button(1)) {
                let values = read.read(cx).values();
                on_ok(values, cx);
            }
        },
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_follow_the_selection_manager() {
        let mut selection = Selection::default();
        selection.toggle(MachinePath::new("src/a.rs"));
        assert_eq!(selection.state(MachinePath::new("src")), NodeState::SelectedBelow);
        assert_eq!(selection.state(MachinePath::new("src/a.rs")), NodeState::Selected);
        // Checking the folder drops the file under it; the file is then under a checked folder.
        selection.toggle(MachinePath::new("src"));
        assert_eq!(selection.selected.len(), 1);
        assert_eq!(selection.state(MachinePath::new("src/a.rs")), NodeState::SelectedAbove);
        // A path under a checked folder can't be toggled.
        selection.toggle(MachinePath::new("src/a.rs"));
        assert_eq!(selection.selected.len(), 1);
        selection.toggle(MachinePath::new("src"));
        assert!(selection.selected.is_empty());
    }
}
