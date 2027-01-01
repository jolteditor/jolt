// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorWindow.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorsSplitters.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/workspace/impl/ProjectEditorTreeSteps.kt
// - platform/platform-api/src/com/intellij/openapi/ui/OnePixelDivider.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt
// - platform/platform-impl/src/com/intellij/ui/docking/impl/DockManagerImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/DockableEditorTabbedContainer.kt
// - platform/platform-impl/src/com/intellij/ide/actions/SplitAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/CloseEditorsActionBase.java
// - platform/platform-impl/src/com/intellij/ide/actions/PinActiveTabAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/SplitterAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/StretchSplitAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/MaximizeEditorInSplitAction.kt

use super::*;
use crate::tab_navigation::TabStep;
use gpui::Div;
use jolt_ui::advanced_settings::{EQUAL_SPLITS, HIDE_TOOL_WINDOWS_ON_DOUBLE_CLICK, MAXIMIZE_IN_SPLITS_ON_DOUBLE_CLICK};
use jolt_ui::splitter::Splitter;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// `EditorWindow.split`: the least part of the room that a side of a split keeps (`minProp`, and `maxProp` less than 1).
const MIN_PROPORTION: f32 = 0.1;

/// `MaximizeEditorInSplitAction.setProportion`: how long the splitters move, and `JBAnimator`'s period.
const MAXIMIZE_DURATION: Duration = Duration::from_millis(350);
const ANIMATION_PERIOD: Duration = Duration::from_millis(16);

/// `StretchSplitAction.moveDivider`: how far it moves the divider, and what both sides keep.
const STRETCH_STEP: f32 = 50.;
const STRETCH_DELTA: f32 = 10.;

/// A splitter that a group is in.
struct SplitterAround {
    id: usize,
    down: bool,
    ratio: f32,
    in_first: bool,
    /// The groups in its two sides.
    sides: [Vec<usize>; 2],
}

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
    /// `EditorsSplitters.getNextWindowImpl`: the group after `side`, or before it, round from the other end.
    fn beside(&self, side: usize, forward: bool) -> Option<usize> {
        let mut leaves = Vec::new();
        self.leaves(&mut leaves);
        let at = leaves.iter().position(|leaf| *leaf == side)?;
        Some(leaves[(at + if forward { 1 } else { leaves.len() - 1 }) % leaves.len()])
    }
    /// The splitters around the group `side`, the nearest first.
    fn around(&self, side: usize) -> Vec<SplitterAround> {
        let Self::Split { id, down, ratio, children } = self else { return Vec::new() };
        let Some(own) = children.iter().position(|child| child.contains(side)) else { return Vec::new() };
        let mut around = children[own].around(side);
        let sides = children.each_ref().map(|child| {
            let mut leaves = Vec::new();
            child.leaves(&mut leaves);
            leaves
        });
        around.push(SplitterAround { id: *id, down: *down, ratio: *ratio, in_first: own == 0, sides });
        around
    }
    /// Every splitter and its proportion.
    fn proportions(&self) -> Vec<(usize, f32)> {
        let Self::Split { id, ratio, children, .. } = self else { return Vec::new() };
        std::iter::once((*id, *ratio)).chain(children.iter().flat_map(Self::proportions)).collect()
    }
    /// `MaximizeEditorInSplitAction`: the proportions that give the group `side` the most room, or half of it to each side once it
    /// has it; and whether it is the first.
    fn maximized(&self, side: usize) -> (Vec<(usize, f32)>, bool) {
        let most = |splitter: SplitterAround| {
            let ratio = if splitter.in_first { 1. - MIN_PROPORTION } else { MIN_PROPORTION };
            (splitter.ratio != ratio).then_some((splitter.id, ratio))
        };
        let maximized: Vec<_> = self.around(side).into_iter().filter_map(most).collect();
        if !maximized.is_empty() {
            return (maximized, true);
        }
        (self.proportions().into_iter().map(|(id, _)| (id, 0.5)).collect(), false)
    }
    pub fn leaves(&self, sides: &mut Vec<usize>) {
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
                *ratio = value.clamp(MIN_PROPORTION, 1. - MIN_PROPORTION)
            } else {
                for child in children.iter_mut() {
                    child.resize(target, value)
                }
            }
        }
    }
    /// `EditorWindow.normalizeProportionsIfNeed`: the groups in one row or column with `side` get equal parts of it.
    fn equalize(&mut self, side: usize) {
        if !EQUAL_SPLITS.is_on() {
            return;
        }
        let around = self.around(side);
        let is_down = around.first().is_some_and(|splitter| splitter.down);
        for (index, splitter) in around.iter().take_while(|splitter| splitter.down == is_down).enumerate() {
            let part = 1. / (2 + index) as f32;
            self.resize(splitter.id, if splitter.in_first { 1. - part } else { part });
        }
    }
    fn prune(&mut self, keep: &impl Fn(usize) -> bool) -> bool {
        match self {
            Self::Leaf(n) => keep(*n),
            Self::Split { children, ratio, .. } => {
                *ratio = ratio.clamp(MIN_PROPORTION, 1. - MIN_PROPORTION);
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
    /// For each group that has gone, the one that was beside it.
    beside_gone: BTreeMap<usize, usize>,
    pub main: Option<gpui::AnyWindowHandle>,
    pub floating: BTreeMap<usize, gpui::AnyWindowHandle>,
    pub dragged: Option<tab_drag::TabDrag>,
    pub image: Option<gpui::WeakEntity<DragImage>>,
    /// Where the dragged tab would go now.
    pub target: Option<tab_drag::DropPlace>,
    pub area: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub panes: BTreeMap<usize, std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>>,
    pub bars: BTreeMap<usize, jolt_ui::scrollbar::TabsScrollBar>,
    pub scroll: BTreeMap<usize, gpui::ScrollHandle>,
    pub activity: BTreeMap<usize, tab_strip::TabsActivity>,
    pub selected: BTreeMap<usize, MachinePathBuf>,
    /// How wide the tabs at a side get in each group, where their divider was dragged (`SIDE_TABS_SIZE_LIMIT_KEY`).
    pub tab_limits: BTreeMap<usize, f32>,
    /// The tab under the mouse and its group, when the tab is cut off.
    pub hovered: Option<(MachinePathBuf, usize)>,
    /// The editors' backgrounds, which the island around them paints.
    pub fills: crate::island::IslandFills,
    /// A tab was pressed to close the one where the button is released (`UIUtil.isCloseClick`).
    pub closing: bool,
    /// The row was pressed beside its tabs. A tab may move away before the button is released.
    pub pressed_beside_tabs: bool,
    /// Moves the splitters as a group is maximized (`activeAnimators`).
    pub moving: Option<gpui::Task<()>>,
}
impl Groups {
    /// How many groups the editor area is split into.
    pub fn count(&self) -> usize {
        let mut sides = Vec::new();
        self.layout.leaves(&mut sides);
        sides.len()
    }
    /// Whether a group is in `window`, the main one or its own.
    pub fn is_in(&self, side: usize, window: &Window) -> bool {
        self.floating.get(&side).copied().or(self.main) == Some(window.window_handle())
    }
    pub fn add(&mut self, side: usize, down: bool, before: bool) -> usize {
        self.next += 1;
        self.layout.split(side, self.next, down, before);
        self.layout.equalize(side);
        self.next
    }
    /// `EditorWindow.removeFromSplitter`: takes the group `side`, which has no tabs left, out of its splitter. The current group is
    /// `current`, or the one beside it when it is that itself.
    fn remove(&mut self, side: usize, current: Option<usize>) {
        let around = self.layout.around(side);
        let Some(splitter) = around.first() else { return };
        // The one that was made first (`EditorWindow.siblings`).
        let other = &splitter.sides[usize::from(splitter.in_first)];
        self.beside_gone.extend(other.iter().min().map(|beside| (side, *beside)));
        self.layout.prune(&|other| other != side);
        if around.len() > 1 {
            let current = current.filter(|current| *current != side && self.layout.contains(*current));
            self.layout.equalize(current.unwrap_or_else(|| self.in_place_of(side)));
        }
    }
    /// The group that is current after `side`, unless that is still there.
    pub fn in_place_of(&self, mut side: usize) -> usize {
        while !self.layout.contains(side) {
            let Some(beside) = self.beside_gone.get(&side) else { return self.layout.first() };
            side = *beside;
        }
        side
    }
}
#[derive(Clone, Copy)]
pub(super) struct DragTab(pub usize, pub usize);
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
            let root = if inline { root.w(size.width).h(size.height) } else { root.size_full() };
            return root.bg(editor::background(cx.theme())).child(snapshot.render(ratio, cx));
        }
        // DockableEditorTabbedContainer.processDropOver creates a fresh
        // TabInfo with only Presentation.text and icon, without tab actions.
        // DragImageDialog's non-opaque JLabel exposes JDialog's control color.
        let theme = cx.theme();
        // The whole window, which is a little larger than the label where the UI is scaled.
        let root = if inline { root.w(self.geometry.width).h(self.geometry.height) } else { root.size_full() };
        root.font(jolt_ui::fonts::image_text_font(jolt_ui::fonts::ui_font(&theme.ui_font_family)))
            .text_size(theme.ui_font_size)
            .bg(theme.color_or("control", if theme.is_dark() { 0x3c3f41 } else { 0xdfdfdf }))
            .child(self.geometry.content(self.name.clone(), self.file, editor_tabs::foreground(theme), None, None, cx))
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
    pub fn outside(position: gpui::Point<Pixels>, mut area: Bounds<Pixels>, window: &Window, cx: &App) -> bool {
        // DockableEditorTabbedContainer.extendAcceptArea; without tabs it takes none.
        let opts = TabOptions::get(cx);
        if TabOptions::hides_tabs(cx) {
            return true;
        }
        if !opts.vertical() {
            let tolerance = px(jolt_ui::jb_tabs::drop::DROP_TOLERANCE);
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
        let ed = match &self.content {
            TabContent::Editor(editor) => editor,
            TabContent::Image(viewer) => {
                let other = image_viewer::ImageViewer::mirror(viewer, cx);
                self.mirrors.insert(side, TabContent::Image(other));
                return;
            }
            TabContent::Notice(text) => return drop(self.mirrors.insert(side, TabContent::Notice(text.clone()))),
            TabContent::Loading(loading) => return drop(self.mirrors.insert(side, TabContent::Loading(loading.clone()))),
            TabContent::Diff(_) | TabContent::Log(_) => return,
        };
        let other = EditorArea::build_content(Opened::Text(ed.read(cx).document().clone()), window, cx);
        if let TabContent::Editor(copy) = &other {
            copy.update(cx, |copy, cx| {
                copy.sync_document(ed, cx);
                // `currentStateAsFileEntry`.
                copy.restore_view(&ed.read(cx).saved_view(cx), cx);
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
        self.tabs
            .iter()
            .position(|t| t.in_side(side) && Some(&t.path) == saved)
            .or_else(|| tab_order::unsorted_members(&self.tabs, side).pop())
    }
    /// The places of a group's tabs in the area's list, in the order in which they show (`JBTabsImpl.getVisibleInfos`).
    pub(super) fn members(&self, side: usize, cx: &App) -> Vec<usize> {
        let members = tab_order::unsorted_members(&self.tabs, side);
        if !TabOptions::get(cx).sorted {
            return members;
        }
        // `sortTabsAlphabetically`: the pinned ones, then the others.
        let mut named: Vec<_> =
            members.into_iter().map(|index| (!self.tabs[index].pinned_in(side), self.tab_title(index, cx), index)).collect();
        named.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| jolt_ui::strings::natural_compare(&a.1, &b.1)));
        named.into_iter().map(|(_, _, index)| index).collect()
    }
    /// `EditorWindow.computeIndexToSelect`: another tab becomes the selected one of `side` in place of that at `index`, which goes.
    pub(super) fn select_neighbor(&mut self, index: usize, side: usize, cx: &App) {
        if self.selected(side) != Some(index) {
            return;
        }
        let members = self.members(side, cx);
        let Some(place) = members.iter().position(|&member| member == index) else { return };
        let tab_of = |path: &MachinePathBuf| members.iter().copied().find(|&member| member != index && self.tabs[member].path == *path);
        let next = match TabOptions::get(cx).on_close {
            NextTab::Left => None,
            NextTab::Right => members.get(place + 1).copied(),
            NextTab::Recent => self.history.recent.iter().find_map(tab_of),
        };
        if let Some(next) = next.or_else(|| tab_drag::neighbor(&members, place)) {
            self.groups.selected.insert(side, self.tabs[next].path.clone());
        }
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
        if let Some(t) = self.tabs.get_mut(i) {
            t.order = tab_drag::raised_order();
            self.groups.activity.entry(t.side).or_default().selected();
            self.history.visit(&t.path);
            self.groups.selected.insert(t.side, t.path.clone());
            self.active = Some(i);
        }
    }
    pub(super) fn normalize_groups(&mut self) {
        let used = |side| self.tabs.iter().any(|t| t.in_side(side));
        let last = match self.groups.layout {
            Layout::Leaf(side) => Some(side),
            Layout::Split { .. } => None,
        };
        let mut sides = Vec::new();
        self.groups.layout.leaves(&mut sides);
        let current = self.active.and_then(|active| self.tabs.get(active)).map(|tab| tab.side);
        for side in sides.into_iter().filter(|side| !used(*side)) {
            self.groups.remove(side, current);
        }
        let is_empty = !self.groups.layout.prune(&used);
        if is_empty {
            self.groups.layout = Layout::default()
        }
        self.groups.floating.retain(|n, _| used(*n));
        self.groups.panes.retain(|n, _| used(*n));
        self.groups.bars.retain(|n, _| used(*n));
        self.groups.scroll.retain(|n, _| used(*n));
        self.groups.activity.retain(|n, _| used(*n));
        self.groups.selected.retain(|side, path| self.tabs.iter().any(|t| t.in_side(*side) && t.path == *path));
        self.tabs.iter_mut().for_each(EditorTab::leave_others);
        self.forget_closed(last.filter(|_| is_empty));
    }
    pub(crate) fn split(&self) -> bool {
        matches!(self.groups.layout, Layout::Split { .. })
    }
    pub(crate) fn preview(&self, i: usize) -> bool {
        self.tabs.get(i).is_some_and(|t| t.preview)
    }
    pub(crate) fn tab_location(&self, path: &MachinePath) -> Option<(usize, usize)> {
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
        self.note_closed(i, side, cx);
        self.keep_view(i, cx);
        self.select_neighbor(i, side, cx);
        if !self.remove_view(i, side) {
            return false;
        }
        let was_active = self.active.take_if(|active| *active == i).is_some();
        self.normalize_groups();
        if was_active {
            let dest = self.groups.in_place_of(side);
            if let Some(index) = self.selected(dest) {
                self.choose_side(index, dest);
                self.activate(index, window, cx);
            }
        }
        cx.notify();
        true
    }
    /// Opens the file in the split to the right of the current group (`EditorTabPlace.RightSplit`),
    /// with the caret at `offset` if there is one. The current group keeps its tab.
    pub(crate) fn open_in_right_split(&mut self, path: MachinePathBuf, offset: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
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
    pub(crate) fn open_all_in_right_split(&mut self, paths: Vec<MachinePathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let mut paths = paths.into_iter();
        let Some(first) = paths.next() else { return };
        self.open_in_right_split(first, None, window, cx);
        for path in paths {
            self.open_in_side(self.side(), path, None, window, cx);
        }
    }

    pub(super) fn open_in_side(
        &mut self,
        dest: usize,
        path: MachinePathBuf,
        offset: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = self.selected(dest);
        let before = self.before_opening(dest, &path, window, cx);
        let index = self.open_tab(dest, selected.or(self.active), path, false, window, cx);
        self.show_too(index, dest, window, cx);
        self.choose_side(index, dest);
        self.normalize_groups();
        self.activate(index, window, cx);
        if let Some(offset) = offset
            && let Some(TabContent::Editor(editor)) = self.tabs.get(index).map(|tab| &tab.content)
        {
            editor.update(cx, |editor, cx| editor.move_caret_and_center(offset, cx));
        }
        self.trim_group(dest, before, cx);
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
                let is_pinned = self.tabs[i].pinned_in(side);
                self.tabs[i].set_pinned(side, !is_pinned);
                self.keep_pinned_first();
            }
            "KeepTabOpen" => self.tabs[i].preview = false,
            "TabList" => self.show_hidden_tabs(side, None, window, cx),
            "CloseAllUnpinnedEditors" => self.close_unpinned(side, |_, _| true, window, cx),
            // `CloseEditorsActionBase` and its subclasses, on the tab's group: from the tab's
            // menu, the Window > Editor Tabs menu or a shortcut.
            "CloseContent" => self.close_tab(i, window, cx),
            "CloseAllEditorsButActive" => self.close_unpinned(side, |other, _| other != i, window, cx),
            "CloseAllEditors" => self.close_where(side, |_, _| true, window, cx),
            "CloseAllToTheLeft" | "CloseAllToTheRight" => {
                let members = self.members(side, cx);
                let Some(place) = members.iter().position(|&member| member == i) else { return false };
                let doomed = if id == "CloseAllToTheLeft" { &members[..place] } else { &members[place + 1..] };
                self.close_unpinned(side, |other, _| doomed.contains(&other), window, cx);
            }
            "CloseAllReadonly" => self.close_unpinned(side, |_, tab| tab.is_read_only(), window, cx),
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
                let (was_open, was_pinned) = (self.tabs[i].in_side(dest), self.tabs[i].pinned_in(side));
                self.tabs[i].preview = false;
                if copy {
                    self.select_group(i);
                    self.show_too(i, dest, window, cx);
                    self.choose_side(i, dest);
                } else {
                    self.select_neighbor(i, side, cx);
                    self.move_to_group(i, dest, cx);
                }
                // `EditorWindow.split`: pinned as in the group that it is from. Another group's tab is a new one.
                if opposite.is_none() {
                    self.tabs[i].set_pinned(dest, was_pinned);
                } else if !was_open {
                    self.tabs[i].set_pinned(dest, false);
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
                let mut added: Vec<(usize, bool)> = Vec::new();
                for other in branch.siblings(side) {
                    for index in tab_order::unsorted_members(&self.tabs, other) {
                        if !self.tabs[index].in_side(side) && !added.iter().any(|new| new.0 == index) {
                            added.push((index, self.tabs[index].pinned_in(other)));
                        }
                    }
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
                self.groups.layout.equalize(side);
                self.active = Some(i);
                for (index, is_pinned) in added {
                    let place = self.place_after(Some(i), side, cx);
                    self.tabs[index].set_pinned(side, is_pinned);
                    tab_order::put(&mut self.tabs, side, index, place);
                    self.keep_pinned_first();
                }
                self.normalize_groups();
                self.activate(i, window, cx);
                self.trim_group(side, super::opening::BeforeOpening::Selected(None), cx);
            }
            "NextSplitter" | "PrevSplitter" => {
                let Some(next) = self.groups.layout.beside(side, id == "NextSplitter") else { return false };
                let Some(tab) = self.selected(next).filter(|_| next != side) else { return false };
                self.choose_side(tab, next);
                self.activate(tab, window, cx);
            }
            "StretchSplitToTop" | "StretchSplitToLeft" | "StretchSplitToBottom" | "StretchSplitToRight" => {
                let down = matches!(id, "StretchSplitToTop" | "StretchSplitToBottom");
                return self.stretch(side, down, matches!(id, "StretchSplitToTop" | "StretchSplitToLeft"), cx);
            }
            "MaximizeEditorInSplit" => {
                let (proportions, _) = self.groups.layout.maximized(side);
                self.move_splitters(proportions, cx);
            }
            _ => {
                let Some(step) = TabStep::of(id) else { return false };
                let members = self.members(side, cx);
                let selected = members.iter().position(|member| *member == i).unwrap_or_default();
                let Some(&tab) = step.target(selected, members.len()).and_then(|target| members.get(target)) else { return false };
                let place = self.place(cx);
                self.choose_side(tab, side);
                self.activate(tab, window, cx);
                self.left_tab(place);
            }
        }
        cx.notify();
        true
    }
    /// `EditorTabbedContainer.doProcessDoubleClick`, on a tab or on the row beside them: a preview tab is kept; otherwise the tool
    /// windows hide or come back, and the group gets the most room or all get the same, as far as the settings have it.
    pub(super) fn double_click_tabs(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        match index.and_then(|index| self.tabs.get_mut(index)) {
            Some(tab) if tab.preview => {
                tab.preview = false;
                cx.notify();
            }
            _ => {
                let (proportions, may_grow) = self.groups.layout.maximized(self.side());
                let maximizes = MAXIMIZE_IN_SPLITS_ON_DOUBLE_CLICK.is_on() && !proportions.is_empty();
                if HIDE_TOOL_WINDOWS_ON_DOUBLE_CLICK.is_on() {
                    cx.emit(EditorAreaEvent::HideToolWindows(maximizes.then_some(!may_grow)));
                }
                if maximizes {
                    self.move_splitters(proportions, cx);
                }
            }
        }
    }
    /// The button was released outside a tab, but perhaps on another, which hears of it after this.
    pub(super) fn end_closing_click(&mut self, cx: &mut Context<Self>) {
        if self.groups.closing {
            let area = cx.entity();
            cx.defer(move |cx| area.update(cx, |area, _| area.groups.closing = false));
        }
    }
    pub(super) fn close_clicked_tab(&mut self, index: usize, side: usize, others: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_side(index, side);
        match others {
            true => self.close_where(side, |other, _| other != index, window, cx),
            false => self.close_label(index, window, cx),
        }
    }
    /// `MaximizeEditorInSplitAction.setProportion`: the splitters go to `proportions` in a moment.
    fn move_splitters(&mut self, proportions: Vec<(usize, f32)>, cx: &mut Context<Self>) {
        let now = self.groups.layout.proportions();
        let from = |id: usize| now.iter().find(|(splitter, _)| *splitter == id).map(|(_, ratio)| *ratio);
        let moves: Vec<_> = proportions.into_iter().filter_map(|(id, to)| Some((id, from(id)?, to))).collect();
        let start = Instant::now();
        self.groups.moving = Some(cx.spawn(async move |this, cx| {
            loop {
                let passed = (start.elapsed().as_secs_f32() / MAXIMIZE_DURATION.as_secs_f32()).min(1.);
                let fraction = if passed < 1. { jolt_ui::easing::EASE.calc(passed) } else { 1. };
                let moved = this.update(cx, |area, cx| {
                    for &(id, from, to) in &moves {
                        area.groups.layout.resize(id, if passed < 1. { from + (to - from) * fraction } else { to });
                    }
                    if passed >= 1. {
                        area.persist(cx);
                    }
                    cx.notify();
                });
                if moved.is_err() || passed >= 1. {
                    return;
                }
                cx.background_executor().timer(ANIMATION_PERIOD).await;
            }
        }));
    }
    /// `StretchSplitAction.stretch`: moves the divider of the nearest splitter in a direction towards its first side or its second.
    fn stretch(&mut self, side: usize, down: bool, shrinks_first: bool, cx: &mut Context<Self>) -> bool {
        let Some(splitter) = self.groups.layout.around(side).into_iter().find(|splitter| splitter.down == down) else { return false };
        let length = |sides: &Vec<usize>| {
            let panes = sides.iter().filter_map(|side| Some(self.groups.panes.get(side)?.get()));
            let ends = panes.map(|pane| if down { (pane.top(), pane.bottom()) } else { (pane.left(), pane.right()) });
            ends.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).map_or(0., |(start, end)| f32::from(end - start))
        };
        let [first, second] = splitter.sides.each_ref().map(length);
        let (shrinking, by) = if shrinks_first { (first, -STRETCH_STEP) } else { (second, STRETCH_STEP) };
        if shrinking > STRETCH_STEP + STRETCH_DELTA {
            self.groups.layout.resize(splitter.id, (first + by) / (first + second));
            self.persist(cx);
            cx.notify();
        }
        true
    }
    /// What the actions on splitters see of the group `side`: whether it can stretch sideways and up or down, and whether it can
    /// be maximized, or else the splitters halved.
    pub(super) fn splitter_state(&self, side: usize) -> ([bool; 2], Option<bool>) {
        let around = self.groups.layout.around(side);
        let stretches = [false, true].map(|down| around.iter().any(|splitter| splitter.down == down));
        (stretches, (!around.is_empty()).then(|| self.groups.layout.maximized(side).1))
    }
    /// `CloseEditorsActionBase.getFilesToClose` without a group in the context, as while a tool window has the focus: the action
    /// closes tabs of every group.
    pub(crate) fn close_in_all_groups(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // It has the tabs of the current group.
        if id == "CloseAllEditorsButActive" {
            return self.active_tab_action(id, window, cx);
        }
        const ACTIONS: [&str; 6] = [
            "CloseAllEditors",
            "CloseAllUnmodifiedEditors",
            "CloseAllUnpinnedEditors",
            "CloseAllReadonly",
            "CloseAllToTheLeft",
            "CloseAllToTheRight",
        ];
        if !ACTIONS.contains(&id) {
            return false;
        }
        let own = self.side();
        let mut sides = Vec::new();
        self.groups.layout.leaves(&mut sides);
        for side in sides {
            let Some(selected) = self.selected(side) else { continue };
            self.choose_side(selected, side);
            match id {
                "CloseAllUnmodifiedEditors" => self.close_unmodified(Some(side), window, cx),
                _ => _ = self.tab_action(id, selected, window, cx),
            }
        }
        if let Some(selected) = self.groups.layout.contains(own).then(|| self.selected(own)).flatten() {
            self.choose_side(selected, own);
            self.select_group(selected);
        }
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
        let shown = selected.map(|i| {
            let t = &self.tabs[i];
            if side == t.side { &t.content } else { &t.mirrors[&side] }
        });
        let breadcrumbs = match shown {
            Some(TabContent::Editor(editor)) => self.breadcrumbs_of(editor, cx),
            _ => None,
        };
        let content = match shown {
            // `EditorColorsScheme.getDefaultBackground`.
            Some(TabContent::Editor(editor)) => {
                let background = editor::background(cx.theme());
                let pane = div().relative().size_full();
                match self.groups.floating.contains_key(&side) {
                    true => pane.bg(background),
                    false => pane.child(self.groups.fills.area(background)),
                }
                .child(image_viewer::with_preview(editor, self.svg_layout(side)))
                .into_any_element()
            }
            Some(TabContent::Notice(_)) if selected.is_some_and(|i| is_diff_key(&self.tabs[i].path)) => {
                crate::clipboard_diff::message_panel(crate::clipboard_diff::CANT_LOAD, cx).into_any_element()
            }
            Some(TabContent::Image(viewer)) => viewer.clone().into_any_element(),
            Some(TabContent::Notice(text)) => self.render_notice(text.clone(), cx).into_any_element(),
            Some(TabContent::Loading(loading)) => {
                let background = editor::background(cx.theme());
                div().relative().size_full().bg(background).child(loading.shown.clone()).into_any_element()
            }
            Some(TabContent::Diff(diff)) => diff.view.clone().into_any_element(),
            Some(TabContent::Log(log)) => log.view.clone().into_any_element(),
            None => self.render_empty(cx).into_any_element(),
        };
        let options = TabOptions::get(cx);
        // `EditorCompositePanel`: the banners over the editor.
        let has_tabs = !TabOptions::hides_tabs(cx);
        let above = !options.vertical() && !options.after() && has_tabs;
        let banners = selected.map_or_else(Vec::new, |index| self.banners(&self.tabs[index], side, cx));
        let count = banners.len();
        let is_under_breadcrumbs = breadcrumbs.is_some_and(|(_, is_above)| is_above);
        let banners: Vec<_> = banners
            .into_iter()
            .enumerate()
            .map(|(index, banner)| banner.tabs_above(above).place(index == 0 && !is_under_breadcrumbs, index + 1 == count))
            .collect();
        let breadcrumbs = breadcrumbs.map(|(panel, is_above)| {
            // `Breadcrumbs.getBackground`.
            let background = editor::background(cx.theme());
            let bar = div().relative().flex_none().w_full();
            let bar = match self.groups.floating.contains_key(&side) {
                true => bar.bg(background),
                false => bar.child(self.groups.fills.area(background)),
            };
            (bar.child(jolt_editor::BreadcrumbsPanel::bar(panel, is_above, cx)), is_above)
        });
        let content = if banners.is_empty() && breadcrumbs.is_none() {
            content
        } else {
            let (above, below) = match breadcrumbs {
                Some((bar, true)) => (Some(bar), None),
                Some((bar, false)) => (None, Some(bar)),
                None => (None, None),
            };
            let content = div().flex_1().min_h_0().child(content);
            div().size_full().flex().flex_col().children(above).children(banners).child(content).children(below).into_any_element()
        };
        let divider = selected.and_then(|_| self.tabs_divider(side, window, cx));
        div().size_full().min_h_0().min_w_0().child(
            div()
                .id(("editor-group", side))
                .relative()
                .map(|pane| self.opens_dropped_files(side, pane, cx))
                .when_some(self.groups.panes.get(&side).cloned(), |d, pane| {
                    d.child(canvas(|_, _, _| {}, move |bounds, _, _, _| pane.set(bounds)).absolute().size_full())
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
                .when(has_tabs && selected.is_some(), |d| d.child(self.render_tabs(side, window, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .relative()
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
                        .child(content),
                )
                .children(divider)
                .children(self.drop_area(side, cx)),
        )
    }
    pub(super) fn render_groups(&self, window: &Window, cx: &Context<Self>) -> Div {
        self.render_layout(&self.groups.layout, window, cx)
    }
    fn render_layout(&self, node: &Layout, window: &Window, cx: &Context<Self>) -> Div {
        let Layout::Split { id, down, ratio, children } = node else { return self.pane(node.first(), window, cx) };
        let (id, down) = (*id, *down);
        // `EditorsSplitters.createSplitter`: with `JBColor.border()` by default.
        let border =
            cx.theme().color_chain(&["EditorPane.splitBorder", "Borders.color"], if cx.theme().is_dark() { 0x323232 } else { 0xC0C0C0 });
        let [first, second] = children.each_ref().map(|child| self.render_layout(child, window, cx));
        let along = |size: gpui::Size<Pixels>| f32::from(if down { size.height } else { size.width });
        let [least_first, least_second] = children.each_ref().map(|child| along(self.minimum_size_of(child, window, cx)));
        let (dragged, moved) = (cx.weak_entity(), cx.weak_entity());
        let splitter = Splitter::new(("editor-splitter", id), down, *ratio, first, second)
            .minimum_sizes(least_first, least_second)
            .limits(MIN_PROPORTION, 1. - MIN_PROPORTION)
            .divider_color(border)
            .on_dragged(move |proportion, cx| {
                let _ = dragged.update(cx, |area, cx| {
                    area.groups.layout.resize(id, proportion);
                    cx.notify();
                });
            })
            .on_moved(move |proportion, cx| {
                let _ = moved.update(cx, |area, cx| {
                    area.groups.layout.resize(id, proportion);
                    area.persist(cx);
                    cx.notify();
                });
            });
        div().size_full().child(splitter)
    }
    /// `Splitter.getMinimumSize`, or a group's.
    fn minimum_size_of(&self, node: &Layout, window: &Window, cx: &App) -> gpui::Size<Pixels> {
        let Layout::Split { down, children, .. } = node else { return self.minimum_size(node.first(), window, cx) };
        let [first, second] = children.each_ref().map(|child| self.minimum_size_of(child, window, cx));
        match down {
            true => gpui::size(first.width.max(second.width), first.height + second.height + px(1.)),
            false => gpui::size(first.width + second.width + px(1.), first.height.max(second.height)),
        }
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
    fn a_group_takes_the_most_room_and_gives_it_back() {
        // 0 | (1 over 2)
        let mut layout = Layout::default();
        layout.split(0, 3, false, false);
        layout.split(3, 4, true, false);
        let ids: Vec<_> = layout.around(4).into_iter().map(|splitter| (splitter.down, splitter.in_first)).collect();
        assert_eq!(ids, [(true, false), (false, false)]);
        assert_eq!((layout.beside(0, true), layout.beside(0, false), layout.beside(4, true)), (Some(3), Some(4), Some(0)));
        let (most, is_maximizing) = layout.maximized(4);
        assert!(is_maximizing && most.iter().all(|(_, ratio)| *ratio == MIN_PROPORTION) && most.len() == 2);
        most.iter().for_each(|&(id, ratio)| layout.resize(id, ratio));
        let (halves, is_maximizing) = layout.maximized(4);
        assert!(!is_maximizing && halves.iter().all(|(_, ratio)| *ratio == 0.5) && halves.len() == 2);
        assert!(layout.maximized(0).1);
        assert!(layout.around(9).is_empty());
    }

    /// `right0.500(0, down0.500(1, 2))`: 0 beside 1 over 2.
    fn written(layout: &Layout) -> String {
        match layout {
            Layout::Leaf(side) => side.to_string(),
            Layout::Split { down, ratio, children, .. } => {
                let way = if *down { "down" } else { "right" };
                format!("{way}{ratio:.3}({}, {})", written(&children[0]), written(&children[1]))
            }
        }
    }

    /// Splits to the right or down, closed groups (`x`) and unsplit ones (`u`), with what the reference has after them.
    #[test]
    fn splits_are_as_in_the_reference() {
        for (equal, steps, expected) in [
            (false, "0r 1d 2x", "right0.500(0, 1) at 1"),
            (false, "0r 1r 0x", "right0.500(1, 2) at 1"),
            (false, "0r 0r 0d 0r 3x", "right0.500(right0.500(right0.500(0, 4), 2), 1) at 0"),
            (false, "0r 1r 1u", "right0.500(0, 1) at 1"),
            (false, "0r 0d 2x", "right0.500(0, 1) at 0"),
            (false, "0r 1r 0r 3x", "right0.500(0, right0.500(1, 2)) at 0"),
            (false, "0r 1r 2r 1x", "right0.500(0, right0.500(2, 3)) at 2"),
            (true, "0r 1d 2x", "right0.500(0, 1) at 1"),
            (true, "0r 1r 2x", "right0.500(0, 1) at 1"),
            (true, "0r 1r 0x", "right0.500(1, 2) at 1"),
            (true, "0r 1r 1x", "right0.500(0, 2) at 2"),
            (true, "0r 1r 2r 3x", "right0.333(0, right0.500(1, 2)) at 2"),
            (true, "0r 0r", "right0.667(right0.500(0, 2), 1) at 2"),
            (true, "0r 0r 0d 0r 3x", "right0.750(right0.667(right0.500(0, 4), 2), 1) at 0"),
            (true, "0r 1d 1r 0x", "down0.500(right0.500(1, 3), 2) at 1"),
            (true, "0d 1r 2d 1u", "down0.500(0, 1) at 1"),
            (true, "0r 1r 1u", "right0.500(0, 1) at 1"),
            (true, "0r 0d 2x", "right0.500(0, 1) at 0"),
            (true, "0r 1r 0r 3x", "right0.500(0, right0.500(1, 2)) at 0"),
            (true, "0r 1r 2r 1x", "right0.333(0, right0.500(2, 3)) at 2"),
            (true, "0r 0r 1d 1x", "right0.500(right0.500(0, 2), 3) at 3"),
        ] {
            let equal = if equal { "true" } else { "false" };
            jolt_ui::advanced_settings::load([(EQUAL_SPLITS.id, equal)]);
            let (mut groups, mut current) = (Groups::default(), 0);
            for step in steps.split(' ') {
                let (side, action) = step.split_at(1);
                let side = side.parse().unwrap();
                current = match action {
                    "x" => {
                        groups.remove(side, Some(side));
                        groups.in_place_of(side)
                    }
                    "u" => {
                        *groups.layout.parent(side).unwrap() = Layout::Leaf(side);
                        groups.layout.equalize(side);
                        side
                    }
                    _ => groups.add(side, action == "d", false),
                };
            }
            assert_eq!(format!("{} at {current}", written(&groups.layout)), expected, "{equal} {steps}");
        }
        jolt_ui::advanced_settings::load([]);
    }

    /// The group beside a closed one becomes the current one, not that of the tab beside.
    #[gpui::test]
    fn closing_a_group_goes_to_the_one_beside(cx: &mut gpui::TestAppContext) {
        let area = tab_drag::tests::area(cx);
        let update = |area: &mut EditorArea, _: &mut Window, cx: &mut Context<EditorArea>| {
            let right = area.groups.add(0, false, false);
            let lower = area.groups.add(right, true, false);
            (area.tabs[0].side, area.tabs[2].side) = (right, lower);
            area.select_group(2);
            area.close(2, cx);
            assert_eq!((area.active, area.side()), (Some(0), right));
            assert_eq!(written(&area.groups.layout), "right0.500(0, 1)");
        };
        area.update(cx, update).unwrap();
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
