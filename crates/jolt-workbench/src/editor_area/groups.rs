// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorWindow.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorsSplitters.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/workspace/impl/ProjectEditorTreeSteps.kt
// - platform/platform-api/src/com/intellij/openapi/ui/OnePixelDivider.java
// - platform/platform-api/src/com/intellij/ui/tabs/TabsUtil.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt
// - platform/platform-impl/src/com/intellij/ui/docking/impl/DockManagerImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/DockableEditorTabbedContainer.kt
// - platform/platform-impl/src/com/intellij/ide/actions/SplitAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/CloseEditorsActionBase.java
// - platform/platform-impl/src/com/intellij/ide/actions/PinActiveTabAction.java

use super::*;
use gpui::{Div, DragMoveEvent, relative};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub(super) enum Layout {
    Leaf(usize),
    Split { id: usize, down: bool, ratio: f32, children: Box<[Layout; 2]> },
}
impl Default for Layout {
    fn default() -> Self {
        Self::Leaf(0)
    }
}
impl Layout {
    pub fn first(&self) -> usize {
        match self {
            Self::Leaf(n) => *n,
            Self::Split { children, .. } => children[0].first(),
        }
    }
    pub fn contains(&self, side: usize) -> bool {
        match self {
            Self::Leaf(n) => *n == side,
            Self::Split { children, .. } => children.iter().any(|c| c.contains(side)),
        }
    }
    pub fn max_id(&self) -> usize {
        match self {
            Self::Leaf(n) => *n,
            Self::Split { id, children, .. } => children[0].max_id().max(children[1].max_id()).max(*id),
        }
    }
    fn split(&mut self, side: usize, id: usize, down: bool, before: bool) {
        match self {
            Self::Leaf(n) if *n == side => {
                let mut children = Box::new([Self::Leaf(side), Self::Leaf(id)]);
                if before {
                    children.swap(0, 1)
                }
                *self = Self::Split { id, down, ratio: 0.5, children }
            }
            Self::Split { children, .. } => {
                for c in children.iter_mut() {
                    c.split(side, id, down, before)
                }
            }
            _ => {}
        }
    }
    fn parent(&mut self, side: usize) -> Option<&mut Self> {
        let Self::Split { children, .. } = self else { return None };
        if children.iter().any(|c| *c == Self::Leaf(side)) {
            return Some(self);
        }
        let Self::Split { children, .. } = self else { unreachable!() };
        children.iter_mut().find_map(|c| c.parent(side))
    }
    fn opposite(&mut self, side: usize) -> Option<usize> {
        let Self::Split { children, .. } = self.parent(side)? else { return None };
        Some(children[usize::from(children[0] == Self::Leaf(side))].first())
    }
    fn leaves(&self, sides: &mut Vec<usize>) {
        match self {
            Self::Leaf(n) => sides.push(*n),
            Self::Split { children, .. } => children.iter().for_each(|child| child.leaves(sides)),
        }
    }
    /// The groups that join `side` when it is unsplit, or `side` and then each splitter around it (`EditorWindow.unsplitAll`).
    fn siblings(&self, side: usize) -> Vec<usize> {
        let Self::Split { children, .. } = self else { return Vec::new() };
        let own = usize::from(!children[0].contains(side));
        let mut siblings = children[own].siblings(side);
        children[1 - own].leaves(&mut siblings);
        siblings
    }
    /// `rightSplitTargetOf`: the group that a file opened from `side` in the right split goes to.
    /// That is the last sibling when it `shows` the file, otherwise the first group in the second
    /// half of the splitter that `side` is the first half of. `None`: a new split.
    fn right_split_target(&mut self, side: usize, shows: impl Fn(usize) -> bool) -> Option<usize> {
        let Self::Split { children, .. } = self.parent(side)? else { return None };
        let mut siblings = Vec::new();
        children.iter().for_each(|child| child.leaves(&mut siblings));
        if let Some(last) = siblings.into_iter().rfind(|n| *n != side)
            && shows(last)
        {
            return Some(last);
        }
        (children[1] != Self::Leaf(side)).then(|| children[1].first())
    }
    fn resize(&mut self, target: usize, value: f32) {
        if let Self::Split { id, ratio, children, .. } = self {
            if *id == target {
                *ratio = value.clamp(0.1, 0.9)
            } else {
                for child in children.iter_mut() {
                    child.resize(target, value)
                }
            }
        }
    }
    fn prune(&mut self, keep: &impl Fn(usize) -> bool) -> bool {
        match self {
            Self::Leaf(n) => keep(*n),
            Self::Split { children, ratio, .. } => {
                *ratio = ratio.clamp(0.1, 0.9);
                let a = children[0].prune(keep);
                let b = children[1].prune(keep);
                if a != b {
                    *self = std::mem::take(&mut children[usize::from(b)])
                }
                a || b
            }
        }
    }
}
#[derive(Default)]
pub(super) struct Groups {
    pub layout: Layout,
    pub next: usize,
    pub main: Option<gpui::AnyWindowHandle>,
    pub floating: BTreeMap<usize, gpui::AnyWindowHandle>,
    pub drag: Option<DragTab>,
    pub image: Option<gpui::WeakEntity<DragImage>>,
    pub target: Option<(usize, Zone)>,
    pub area: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub panes: BTreeMap<usize, std::rc::Rc<std::cell::Cell<gpui::Size<Pixels>>>>,
    pub bars: BTreeMap<usize, jolt_ui::scrollbar::TabsScrollBar>,
    pub scroll: BTreeMap<usize, gpui::ScrollHandle>,
    pub activity: BTreeMap<usize, tab_strip::TabsActivity>,
    pub selected: BTreeMap<usize, PathBuf>,
    /// How wide the tabs at a side get in each group, where their divider was dragged (`SIDE_TABS_SIZE_LIMIT_KEY`).
    pub tab_limits: BTreeMap<usize, f32>,
    /// The tab under the mouse and its group, when the tab is cut off.
    pub hovered: Option<(usize, usize)>,
    /// The editors' backgrounds, which the island around them paints.
    pub fills: crate::island::IslandFills,
}
impl Groups {
    /// How many groups the editor area is split into.
    pub fn count(&self) -> usize {
        let mut sides = Vec::new();
        self.layout.leaves(&mut sides);
        sides.len()
    }
    fn add(&mut self, side: usize, down: bool, before: bool) -> usize {
        self.next += 1;
        self.layout.split(side, self.next, down, before);
        self.next
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Zone {
    Center,
    Left,
    Right,
    Top,
    Bottom,
}
impl Zone {
    // TabsUtil.getDropSideFor partitions the rectangle into four trapezoids
    // and a centre. Registry ide.tabbedPane.dragToSplitRatio defaults to 0.2.
    fn at(x: f32, y: f32) -> Self {
        [(1. - x, Self::Right), (x, Self::Left), (1. - y, Self::Bottom), (y, Self::Top)]
            .into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .filter(|(d, _)| *d < 0.2)
            .map_or(Self::Center, |(_, z)| z)
    }
    fn overlay(self, cx: &App) -> Div {
        let theme = cx.theme();
        let fill = theme.color_or("DragAndDrop.areaBackground", if theme.is_dark() { 0x404A57 } else { 0x3D7DCC });
        let half = relative(0.5);
        let d = div().absolute().size_full().rounded(px(theme.int("Island.arc", 16) as f32 / 2.)).bg(fill);
        match self {
            Self::Left => d.top_0().left_0().w(half),
            Self::Right => d.top_0().right_0().w(half),
            Self::Top => d.left_0().top_0().h(half),
            Self::Bottom => d.left_0().bottom_0().h(half),
            Self::Center => d.top_0().left_0(),
        }
    }
}
#[derive(Clone, Copy)]
pub(super) struct DragTab(pub usize, pub usize);
struct Resize(usize);
struct DividerImage;
impl Render for DividerImage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

// DockManagerImpl.MyDragSession preserves the component
// aspect ratio with a 220-point longest edge and truncates both dimensions.
fn thumbnail_size(size: gpui::Size<Pixels>) -> (gpui::Size<Pixels>, f32) {
    let scale = 220.0 / f64::from(f32::from(size.width.max(size.height)));
    let scaled = size.map(|length| px((f64::from(f32::from(length)) * scale).floor().max(1.) as f32));
    (scaled, scale as f32)
}
struct DragLabel {
    thumbnail: Option<jolt_editor::EditorThumbnail>,
    outside: bool,
    name: SharedString,
    file: &'static str,
    geometry: TabGeometry,
    source: gpui::AnyWindowHandle,
}
impl DragLabel {
    fn image_size(&self) -> gpui::Size<Pixels> {
        if self.outside
            && let Some(snapshot) = &self.thumbnail
        {
            thumbnail_size(snapshot.size()).0
        } else {
            gpui::size(self.geometry.width, self.geometry.height)
        }
    }
}
impl Render for DragLabel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inline = window.window_handle() == self.source;
        // IslandsUICustomization.isRoundedTabDuringDrag and WindowRoundedCornersManager.
        let rounded = cx.theme().is_islands() && (inline || cfg!(target_os = "windows"));
        let root = div()
            .overflow_hidden()
            .when(rounded, |d| d.rounded(jolt_ui::popup_menu::window_corner_radius(cx.theme())))
            .when(!cfg!(target_os = "macos") || inline, |d| d.opacity(jolt_ui::drag_image::DIALOG_OPACITY));
        if self.outside
            && let Some(snapshot) = &self.thumbnail
        {
            let (size, ratio) = thumbnail_size(snapshot.size());
            return root.w(size.width).h(size.height).bg(editor::background(cx.theme())).child(snapshot.render(ratio, cx));
        }
        // DockableEditorTabbedContainer.processDropOver creates a fresh
        // TabInfo with only Presentation.text and icon, without tab actions.
        // DragImageDialog's non-opaque JLabel exposes JDialog's control color.
        let theme = cx.theme();
        root.w(self.geometry.width)
            .h(self.geometry.height)
            .font(jolt_ui::fonts::image_text_font(jolt_ui::fonts::ui_font(&theme.ui_font_family)))
            .text_size(theme.ui_font_size)
            .bg(theme.color_or("control", if theme.is_dark() { 0x3c3f41 } else { 0xdfdfdf }))
            .child(self.geometry.content(self.name.clone(), self.file, editor_tabs::foreground(theme), None, cx))
    }
}

pub(super) struct DragImage {
    label: Entity<DragLabel>,
    popup: Option<std::rc::Rc<jolt_ui::drag_image::DragWindow>>,
    offset: gpui::Point<Pixels>,
    size: gpui::Size<Pixels>,
    source: gpui::AnyWindowHandle,
}
impl DragImage {
    pub fn start(
        owner: gpui::WeakEntity<EditorArea>,
        drag: DragTab,
        name: SharedString,
        file: &'static str,
        offset: gpui::Point<Pixels>,
        window: &Window,
        cx: &mut App,
    ) -> Entity<Self> {
        // Capture the dragged view, even if a different tab is selected.
        let thumbnail = owner
            .read_with(cx, |area, _| {
                let t = area.tabs.get(drag.0)?;
                let content = if t.side == drag.1 { &t.content } else { t.mirrors.get(&drag.1)? };
                match content {
                    TabContent::Editor(ed) => Some(ed.clone()),
                    _ => None,
                }
            })
            .ok()
            .flatten()
            .map(|ed| ed.update(cx, |ed, cx| ed.thumbnail(window, cx)));
        // GPUI only sends DragMoveEvent after the move that starts a drag.
        let outside =
            owner.read_with(cx, |area, cx| Self::outside(window.mouse_position(), area.groups.area.get(), window, cx)).unwrap_or_default();
        let source = window.window_handle();
        let geometry = TabGeometry::new(&name, TabKind::Drop, window, cx);
        let label = cx.new(|_| DragLabel { name, file, geometry, thumbnail, outside, source });
        let size = label.read(cx).image_size();
        cx.new(|cx| {
            let popup = jolt_ui::drag_image::DragWindow::open(label.clone(), size, window, cx);
            Self { label, popup, size, offset, source }
        })
    }
    fn outside(position: gpui::Point<Pixels>, mut area: Bounds<Pixels>, window: &Window, cx: &App) -> bool {
        // DockableEditorTabbedContainer.extendAcceptArea, TabsUtil.UNSCALED_DROP_TOLERANCE.
        let opts = TabOptions::get(cx);
        if !opts.vertical() && !opts.hidden() {
            let tolerance = px(15.);
            if !opts.after() {
                area.origin.y -= tolerance
            }
            area.size.height += tolerance;
        }
        !area.contains(&position) || !Bounds::new(gpui::Point::default(), window.viewport_size()).contains(&position)
    }
    pub fn follow(&mut self, position: gpui::Point<Pixels>, area: Bounds<Pixels>, window: &Window, cx: &mut App) {
        let outside = Self::outside(position, area, window, cx);
        if self.label.read(cx).outside != outside {
            self.size = self.label.update(cx, |label, cx| {
                label.outside = outside;
                cx.notify();
                label.image_size()
            });
        }
        if let Some(popup) = &self.popup {
            popup.move_to(window, position, self.size, cx)
        }
    }
}
impl Render for DragImage {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let inline = window.window_handle() == self.source && !self.popup.as_ref().is_some_and(|p| p.visible());
        div().when(inline, |d| {
            let offset = jolt_ui::drag_image::inline_offset(window.mouse_position(), self.offset, self.size, window.viewport_size());
            d.relative().left(offset.x).top(offset.y).child(self.label.clone())
        })
    }
}
impl EditorTab {
    pub(super) fn in_side(&self, side: usize) -> bool {
        self.side == side || self.mirrors.contains_key(&side)
    }
    pub(super) fn mirror(&mut self, side: usize, window: &mut Window, cx: &mut Context<EditorArea>) {
        if self.in_side(side) {
            return;
        }
        let TabContent::Editor(ed) = &self.content else {
            if let TabContent::Notice(text) = &self.content {
                self.mirrors.insert(side, TabContent::Notice(text.clone()));
            }
            return;
        };
        let other = EditorArea::build_content(Opened::Text(ed.read(cx).document().clone()), window, cx);
        if let TabContent::Editor(copy) = &other {
            copy.update(cx, |copy, cx| {
                copy.sync_document(ed, cx);
                copy.restore_viewport(ed.read(cx).viewport(), cx);
            });
        }
        self.mirrors.insert(side, other);
    }
}
impl EditorArea {
    pub(super) fn side(&self) -> usize {
        self.active
            .and_then(|i| self.tabs.get(i))
            .filter(|t| self.groups.layout.contains(t.side))
            .map_or_else(|| self.groups.layout.first(), |t| t.side)
    }
    pub(super) fn selected(&self, side: usize) -> Option<usize> {
        if self.side() == side
            && let Some(i) = self.active.filter(|i| self.tabs.get(*i).is_some_and(|t| t.in_side(side)))
        {
            return Some(i);
        }
        let saved = self.groups.selected.get(&side);
        self.tabs.iter().position(|t| t.in_side(side) && Some(&t.path) == saved).or_else(|| self.tabs.iter().rposition(|t| t.in_side(side)))
    }
    pub(super) fn choose_side(&mut self, i: usize, side: usize) {
        if let Some(t) = self.tabs.get_mut(i)
            && t.side != side
            && let Some(other) = t.mirrors.remove(&side)
        {
            t.mirrors.insert(t.side, std::mem::replace(&mut t.content, other));
            t.side = side;
        }
    }
    pub(super) fn select_group(&mut self, i: usize) {
        if let Some(t) = self.tabs.get(i) {
            self.groups.activity.entry(t.side).or_default().selected();
            if !t.is_diff() {
                self.history.visit(&t.path);
            }
            self.groups.selected.insert(t.side, t.path.clone());
            self.active = Some(i);
        }
    }
    pub(super) fn normalize_groups(&mut self) {
        let used = |side| self.tabs.iter().any(|t| t.in_side(side));
        if !self.groups.layout.prune(&used) {
            self.groups.layout = Layout::default()
        }
        self.groups.floating.retain(|n, _| used(*n));
        self.groups.panes.retain(|n, _| used(*n));
        self.groups.bars.retain(|n, _| used(*n));
        self.groups.scroll.retain(|n, _| used(*n));
        self.groups.activity.retain(|n, _| used(*n));
        self.groups.selected.retain(|side, path| self.tabs.iter().any(|t| t.in_side(*side) && t.path == *path));
    }
    pub(crate) fn split(&self) -> bool {
        matches!(self.groups.layout, Layout::Split { .. })
    }
    pub(crate) fn preview(&self, i: usize) -> bool {
        self.tabs.get(i).is_some_and(|t| t.preview)
    }
    pub(crate) fn pinned(&self, i: usize) -> bool {
        self.tabs.get(i).is_some_and(|t| t.pinned)
    }
    pub(crate) fn tab_location(&self, path: &Path) -> Option<(usize, usize)> {
        self.tabs.iter().enumerate().find(|(_, tab)| tab.path == path).map(|(i, tab)| (i, tab.side))
    }
    pub(super) fn remove_view(&mut self, i: usize, side: usize) -> bool {
        let Some(t) = self.tabs.get_mut(i) else { return false };
        if t.side != side {
            return t.mirrors.remove(&side).is_some();
        }
        let Some((dest, content)) = t.mirrors.pop_first() else { return false };
        t.side = dest;
        t.content = content;
        true
    }
    pub(super) fn close_view(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.tabs.get(i).filter(|t| !t.mirrors.is_empty()) else { return false };
        let side = tab.side;
        if self.tabs.iter().enumerate().any(|(j, t)| j != i && t.in_side(side)) {
            self.closed.retain(|old| old.path != tab.path || old.side != side);
            self.closed.push(ClosedTab {
                path: tab.path.clone(),
                side,
                index: i,
                pinned: tab.pinned,
                view: workspace::view(&tab.content, cx),
            });
        }
        if !self.remove_view(i, side) {
            return false;
        }
        self.normalize_groups();
        if self.active == Some(i) {
            self.active = None;
            let dest = if self.groups.layout.contains(side) { side } else { self.groups.layout.first() };
            if let Some(index) = self.selected(dest) {
                self.choose_side(index, dest);
                self.activate(index, window, cx);
            }
        }
        cx.notify();
        true
    }
    pub(super) fn reorder(&mut self, drag: &DragTab, to: usize, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.groups.drag = None;
        self.groups.target = None;
        if self.groups.floating.contains_key(&side) {
            return;
        }
        let from = drag.0;
        if from >= self.tabs.len() {
            return;
        }
        self.choose_side(from, drag.1);
        let mut tab = self.tabs.remove(from);
        tab.mirrors.remove(&side);
        tab.side = side;
        tab.preview = false;
        let to = to.min(self.tabs.len());
        self.tabs.insert(to, tab);
        self.normalize_groups();
        self.activate(to, window, cx)
    }

    /// Opens the file in the split to the right of the current group (`EditorTabPlace.RightSplit`),
    /// with the caret at `offset` if there is one. The current group keeps its tab.
    pub(crate) fn open_in_right_split(&mut self, path: PathBuf, offset: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        // `createSplitWindow`: a window without tabs isn't split.
        let side = self.side();
        if !self.tabs.iter().any(|tab| tab.in_side(side)) {
            return match offset {
                Some(offset) => self.navigate_to(path, offset, true, window, cx),
                None => self.open(path, window, cx),
            };
        }
        self.remember(cx);
        let shows = |n: usize| self.tabs.iter().any(|tab| tab.path == path && tab.in_side(n));
        let target = self.groups.layout.right_split_target(side, shows);
        let dest = target.unwrap_or_else(|| self.groups.add(side, false, false));
        self.open_in_side(dest, path, offset, window, cx);
    }

    /// Opens `paths` in one right split, the first being the one it is created for
    /// (`OpenInRightSplitAction.openInRightSplit`).
    pub(crate) fn open_all_in_right_split(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let mut paths = paths.into_iter();
        let Some(first) = paths.next() else { return };
        self.open_in_right_split(first, None, window, cx);
        for path in paths {
            self.open_in_side(self.side(), path, None, window, cx);
        }
    }

    pub(super) fn open_in_side(&mut self, dest: usize, path: PathBuf, offset: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let after = self.selected(dest).or(self.active);
        let index = self.open_tab(dest, after, path, false, window, cx);
        self.tabs[index].mirror(dest, window, cx);
        self.choose_side(index, dest);
        self.normalize_groups();
        self.activate(index, window, cx);
        if let Some(offset) = offset
            && let Some(TabContent::Editor(editor)) = self.tabs.get(index).map(|tab| &tab.content)
        {
            editor.update(cx, |editor, cx| editor.move_caret_and_center(offset, cx));
        }
        self.trim_group(dest, cx);
    }

    pub(crate) fn tab_action(&mut self, id: &str, i: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if i >= self.tabs.len() {
            return false;
        }
        let side = self.tabs[i].side;
        match id {
            "EditSourceInNewWindow" => self.detach(i, None, window, cx),
            "ConfigureEditorTabs" => {
                let name = self.root.file_name().unwrap_or_default().to_string_lossy().into_owned();
                jolt_settings::open_at(Some((name.into(), self.root.clone())), "editor.preferences.tabs", cx);
            }
            "PinActiveEditorTab" => {
                self.tabs[i].preview = false;
                self.tabs[i].pinned ^= true;
            }
            "KeepTabOpen" => self.tabs[i].preview = false,
            "TabList" => self.show_hidden_tabs(side, None, window, cx),
            "CloseAllUnpinnedEditors" => self.close_unpinned(side, |_, _| true, window, cx),
            // `CloseEditorsActionBase` and its subclasses, on the tab's group: from the tab's
            // menu, the Window > Editor Tabs menu or a shortcut.
            "CloseContent" => self.close_tab(i, window, cx),
            "CloseAllEditorsButActive" => self.close_unpinned(side, |other, _| other != i, window, cx),
            "CloseAllEditors" => self.close_where(side, |_, _| true, window, cx),
            "CloseAllToTheLeft" => self.close_unpinned(side, |other, _| other < i, window, cx),
            "CloseAllToTheRight" => self.close_unpinned(side, |other, _| other > i, window, cx),
            "CloseAllReadonly" => self.close_unpinned(
                side,
                |_, path| std::fs::metadata(path).is_ok_and(|metadata| metadata.permissions().readonly()),
                window,
                cx,
            ),
            "SplitVertically"
            | "SplitHorizontally"
            | "OpenEditorInOppositeTabGroup"
            | "MoveTabRight"
            | "MoveTabDown"
            | "MoveEditorToOppositeTabGroup" => {
                let copy = matches!(id, "SplitVertically" | "SplitHorizontally" | "OpenEditorInOppositeTabGroup");
                let opposite = if matches!(id, "OpenEditorInOppositeTabGroup" | "MoveEditorToOppositeTabGroup") {
                    self.groups.layout.opposite(side)
                } else {
                    None
                };
                if !copy && opposite.is_none() && self.tabs.iter().filter(|t| t.in_side(side)).count() < 2 {
                    return false;
                }
                let dest = opposite.unwrap_or_else(|| self.groups.add(side, matches!(id, "SplitHorizontally" | "MoveTabDown"), false));
                self.tabs[i].preview = false;
                if copy {
                    self.select_group(i);
                    self.tabs[i].mirror(dest, window, cx);
                    self.choose_side(i, dest);
                } else {
                    self.tabs[i].mirrors.remove(&dest);
                    self.tabs[i].side = dest;
                }
                self.normalize_groups();
                self.activate(i, window, cx);
            }
            "ChangeSplitOrientation" => {
                if let Some(Layout::Split { down, .. }) = self.groups.layout.parent(side) {
                    *down = !*down
                }
            }
            "Unsplit" | "UnsplitAll" => {
                let layout = &mut self.groups.layout;
                let branch = if id == "UnsplitAll" {
                    layout
                } else if let Some(p) = layout.parent(side) {
                    p
                } else {
                    return false;
                };
                // `EditorWindow.unsplit`: each tab the group doesn't have is added after its selected one, so that the last one
                // comes first, and the pinned ones are put first after each.
                let mut added: Vec<PathBuf> = Vec::new();
                for other in branch.siblings(side) {
                    let new = self.tabs.iter().filter(|tab| tab.in_side(other) && !tab.in_side(side) && !added.contains(&tab.path));
                    added.extend(new.map(|tab| tab.path.clone()).collect::<Vec<_>>());
                }
                for t in &mut self.tabs {
                    let mut removed = None;
                    if !t.in_side(side)
                        && !branch.contains(t.side)
                        && let Some(n) = t.mirrors.keys().copied().find(|n| branch.contains(*n))
                    {
                        let content = t.mirrors.remove(&n).unwrap();
                        t.mirrors.insert(side, content);
                    }
                    t.mirrors.retain(|n, _| !branch.contains(*n) || *n == side);
                    if branch.contains(t.side) {
                        removed = t.mirrors.remove(&side);
                        t.side = side;
                    }
                    if let Some(content) = removed {
                        t.content = content
                    }
                }
                *branch = Layout::Leaf(side);
                let selected = self.tabs[i].path.clone();
                let (mut moved, tabs): (Vec<_>, Vec<_>) =
                    std::mem::take(&mut self.tabs).into_iter().partition(|tab| added.contains(&tab.path));
                moved.sort_by_key(|tab| added.iter().position(|path| *path == tab.path));
                self.tabs = tabs;
                self.active = self.tabs.iter().position(|tab| tab.path == selected);
                for tab in moved {
                    self.tabs.insert(self.active.map_or(0, |active| active + 1), tab);
                    self.keep_pinned_first();
                }
                let i = self.active.unwrap_or(0);
                self.normalize_groups();
                self.activate(i, window, cx);
                self.trim_group(side, cx);
            }
            "NextTab" | "PreviousTab" => {
                let n = self.tabs.len();
                let forward = id == "NextTab";
                if let Some(j) = (1..=n).map(|d| if forward { (i + d) % n } else { (i + n - d) % n }).find(|j| self.tabs[*j].in_side(side))
                {
                    self.choose_side(j, side);
                    self.activate(j, window, cx);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }
    pub(crate) fn active_tab_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.active.is_some_and(|i| self.tab_action(id, i, window, cx))
    }
    pub(super) fn over_main_editor(&self, position: gpui::Point<Pixels>, window: &Window, cx: &mut App) -> bool {
        let Some(main) = self.groups.main else { return false };
        main.update(cx, |_, target, _| jolt_ui::drag_image::over_rect(window, position, target, self.groups.area.get())).unwrap_or(false)
    }
    pub(super) fn pane(&self, side: usize, window: &Window, cx: &Context<Self>) -> Div {
        let selected = self.selected(side);
        let content = match selected.map(|i| {
            let t = &self.tabs[i];
            if side == t.side { &t.content } else { &t.mirrors[&side] }
        }) {
            // `EditorColorsScheme.getDefaultBackground`.
            Some(TabContent::Editor(editor)) => {
                let background = editor::background(cx.theme());
                let pane = div().relative().size_full();
                match self.groups.floating.contains_key(&side) {
                    true => pane.bg(background),
                    false => pane.child(self.groups.fills.area(background)),
                }
                .child(editor.clone())
                .into_any_element()
            }
            Some(TabContent::Notice(text)) => self.render_notice(text.clone(), cx).into_any_element(),
            Some(TabContent::Diff(diff)) => diff.view.clone().into_any_element(),
            None => self.render_empty(cx).into_any_element(),
        };
        let options = TabOptions::get(cx);
        // `EditorCompositePanel`: the banners over the editor.
        let above = !options.vertical() && !options.after() && !options.hidden();
        let banners = selected.map_or_else(Vec::new, |index| self.banners(&self.tabs[index], side, cx));
        let count = banners.len();
        let banners: Vec<_> =
            banners.into_iter().enumerate().map(|(index, banner)| banner.tabs_above(above).place(index == 0, index + 1 == count)).collect();
        let content = if banners.is_empty() {
            content
        } else {
            div().size_full().flex().flex_col().children(banners).child(div().flex_1().min_h_0().child(content)).into_any_element()
        };
        let divider = selected.and_then(|_| self.tabs_divider(side, window, cx));
        div().size_full().min_h_0().min_w_0().child(
            div()
                .id(("editor-group", side))
                .relative()
                .map(|pane| self.opens_dropped_files(side, pane, cx))
                .when_some(self.groups.panes.get(&side).cloned(), |d, pane| {
                    d.child(canvas(|_, _, _| {}, move |bounds, _, _, _| pane.set(bounds.size)).absolute().size_full())
                })
                .flex()
                .when(!options.vertical() && !options.after(), |d| d.flex_col())
                .when(!options.vertical() && options.after(), |d| d.flex_col_reverse())
                .when(options.vertical() && options.after(), |d| d.flex_row_reverse())
                .size_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                // `JBEditorTabsBorder`: a line along the top of the tabs and the editor in the main toolbar's border color,
                // wherever the tabs are, and without them too. A row on top holds it.
                .when(selected.is_some(), |d| {
                    let color = jolt_ui::current_theme::main_toolbar::border_color(cx.theme());
                    d.when(!above, |d| d.pt(editor_tabs::TOP_BORDER))
                        .child(div().absolute().top_0().left_0().right_0().h(editor_tabs::TOP_BORDER).bg(color))
                })
                .when(!options.hidden() && selected.is_some(), |d| d.child(self.render_tabs(side, window, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .relative()
                        .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DragTab>, _, cx| {
                            let old = this.groups.target;
                            if event.bounds.contains(&event.event.position) {
                                let delta = event.event.position - event.bounds.origin;
                                let zone = Zone::at(delta.x / event.bounds.size.width, delta.y / event.bounds.size.height);
                                let same = event.drag(cx).1 == side;
                                this.groups.target = (!(same
                                    && (zone == Zone::Center || this.tabs.iter().filter(|t| t.in_side(side)).count() == 1)))
                                    .then_some((side, zone));
                            } else if old.is_some_and(|(n, _)| n == side) {
                                this.groups.target = None
                            }
                            if this.groups.target != old {
                                cx.notify()
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                if let Some(i) = selected
                                    && !this.groups.floating.contains_key(&side)
                                    && this.side() != side
                                {
                                    this.choose_side(i, side);
                                    this.select_group(i);
                                    cx.notify();
                                }
                            }),
                        )
                        .child(content)
                        .when_some(self.groups.target.filter(|(n, _)| *n == side && cx.has_active_drag()), |d, (_, zone)| {
                            d.child(gpui::deferred(zone.overlay(cx)))
                        }),
                )
                .children(divider)
                .on_drop(cx.listener(move |this, drag: &DragTab, window, cx| {
                    if this.groups.floating.contains_key(&side) {
                        this.groups.drag = None;
                        this.groups.target = None;
                        return;
                    }
                    let Some((_, zone)) = this.groups.target.take().filter(|(n, _)| *n == side) else {
                        if drag.1 != side {
                            this.reorder(drag, this.tabs.len(), side, window, cx)
                        }
                        return;
                    };
                    let dest = if zone == Zone::Center {
                        side
                    } else {
                        this.groups.add(side, matches!(zone, Zone::Top | Zone::Bottom), matches!(zone, Zone::Left | Zone::Top))
                    };
                    this.reorder(drag, drag.0, dest, window, cx)
                })),
        )
    }
    pub(super) fn render_groups(&self, window: &Window, cx: &Context<Self>) -> Div {
        self.render_layout(&self.groups.layout, window, cx)
    }
    fn render_layout(&self, node: &Layout, window: &Window, cx: &Context<Self>) -> Div {
        let Layout::Split { id, down, ratio, children } = node else { return self.pane(node.first(), window, cx) };
        let (id, down, ratio) = (*id, *down, relative(*ratio));
        let first = self.render_layout(&children[0], window, cx);
        // `EditorsSplitters.createSplitter`: with `JBColor.border()` by default.
        let border =
            cx.theme().color_chain(&["EditorPane.splitBorder", "Borders.color"], if cx.theme().is_dark() { 0x323232 } else { 0xC0C0C0 });
        // OnePixelDivider.isInDragZone, registry key ide.splitter.mouseZone.
        let zone = px(6.);
        let handle = div()
            .id(("editor-divider", id))
            .absolute()
            .when(down, |d| d.top(-zone).left_0().h(zone * 2.).w_full().cursor_row_resize())
            .when(!down, |d| d.left(-zone).top_0().w(zone * 2.).h_full().cursor_col_resize())
            .on_drag(Resize(id), |_, _, _, cx| cx.new(|_| DividerImage));
        let divider = div()
            .relative()
            .flex_none()
            .bg(border)
            .when(down, |d| d.h(px(1.)).w_full())
            .when(!down, |d| d.w(px(1.)).h_full())
            .child(gpui::deferred(handle));
        div()
            .min_w_0()
            .min_h_0()
            .size_full()
            .flex()
            .when(down, |d| d.flex_col())
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<Resize>, _, cx| {
                if event.drag(cx).0 != id {
                    return;
                }
                let delta = event.event.position - event.bounds.origin;
                let size = event.bounds.size;
                this.groups.layout.resize(id, if down { delta.y / size.height } else { delta.x / size.width });
                cx.notify();
            }))
            .child(first.flex_none().when(down, |d| d.h(ratio)).when(!down, |d| d.w(ratio)))
            .child(divider)
            .child(self.render_layout(&children[1], window, cx).flex_1())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_preview_preserves_aspect_and_truncates() {
        let size = |w, h| gpui::size(px(w), px(h));
        assert_eq!(thumbnail_size(size(800., 1000.)).0, size(176., 220.));
        // 1200 * (220.0 / 1200) is just below 220 in double precision.
        assert_eq!(thumbnail_size(size(800., 1200.)).0, size(146., 219.));
        assert_eq!(thumbnail_size(size(1200., 800.)).0, size(219., 146.));
    }
    #[test]
    fn trapezoids_follow_the_closest_relative_edge() {
        assert_eq!(Zone::at(0.05, 0.1), Zone::Left);
        assert_eq!(Zone::at(0.3, 0.1), Zone::Top);
        assert_eq!(Zone::at(0.3, 0.3), Zone::Center);
        assert_eq!(Zone::at(0.85, 0.95), Zone::Bottom);
        assert_eq!(Zone::at(0.85, 0.5), Zone::Right);
    }
    #[test]
    fn nested_split_survives_roundtrip_and_local_collapse() {
        let mut groups = Groups::default();
        let right = groups.add(0, false, false);
        let top = groups.add(right, true, true);
        groups.layout.resize(top, 0.8);
        assert_eq!(groups.layout.opposite(right), Some(top));
        assert_eq!(groups.layout.opposite(0), Some(top));
        let mut restored: Layout = serde_json::from_str(&serde_json::to_string(&groups.layout).unwrap()).unwrap();
        assert_eq!(restored, groups.layout);
        assert!(restored.prune(&|n| n != right));
        assert_eq!(restored.opposite(0), Some(top));
        assert!(restored.prune(&|n| n == top));
        assert_eq!(restored, Layout::Leaf(top));
    }
    #[test]
    fn the_nearest_groups_join_first_when_all_are_unsplit() {
        let mut groups = Groups::default();
        let right = groups.add(0, false, false);
        let lower = groups.add(right, true, false);
        assert_eq!(groups.layout.siblings(lower), [right, 0]);
        assert_eq!(groups.layout.siblings(0), [right, lower]);
        assert_eq!(groups.layout.parent(right).unwrap().siblings(right), [lower]);
    }
    #[test]
    fn a_right_split_reuses_the_group_on_the_right() {
        let mut groups = Groups::default();
        assert_eq!(groups.layout.right_split_target(0, |_| false), None);
        let right = groups.add(0, false, false);
        assert_eq!(groups.layout.right_split_target(0, |_| false), Some(right));
        // From the right group itself: a new split, unless its sibling shows the file.
        assert_eq!(groups.layout.right_split_target(right, |_| false), None);
        assert_eq!(groups.layout.right_split_target(right, |n| n == 0), Some(0));
        let lower = groups.add(right, true, false);
        assert_eq!(groups.layout.right_split_target(0, |_| false), Some(right));
        assert_eq!(groups.layout.right_split_target(0, |n| n == lower), Some(lower));
    }
    #[test]
    fn changing_one_divider_leaves_its_sibling_untouched() {
        let mut groups = Groups::default();
        let right = groups.add(0, false, false);
        let lower = groups.add(right, true, false);
        let left = groups.add(0, true, false);
        let before = serde_json::to_value(groups.layout.parent(left).unwrap()).unwrap();
        groups.layout.resize(lower, -1.);
        assert!(matches!(groups.layout.parent(right),Some(Layout::Split{ratio,..}) if *ratio==0.1));
        assert_eq!(serde_json::to_value(groups.layout.parent(left).unwrap()).unwrap(), before);
    }
}
