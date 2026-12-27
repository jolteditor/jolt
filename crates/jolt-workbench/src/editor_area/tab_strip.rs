// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBEditorTabsBorder.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/TabLabel.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/TabSideSplitter.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/MultiRowLayout.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayout.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayoutStrategy.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorTabbedContainer.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/tabActions/CloseTab.kt
// - platform/platform-impl/src/com/intellij/ide/actions/TabListAction.java

//! The rows or the column of a group's tabs, scrolled by the wheel or the thin bar over it, with its buttons: the tabs' actions,
//! and the list of the tabs that don't fit.

use gpui::{Point, StatefulInteractiveElement as _};
use jolt_ui::list_popup::{CustomRow, ListEntry, ListItem, ListPopup, ListStyle, PopupWindow};
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::scrollbar::{ScrollRange, TabsScrollBar};
use jolt_ui::size_aware::{height_for_width, with_allocation};

use super::tab_drag::{self, DROP_TOLERANCE};
use super::tab_layout::{self, SingleRow, TabsLayout};
use super::tab_rows::{Arrangement, Place, RowLabel, Rows};
use super::*;

/// `EDITOR_TABS_ENTRY_POINT_ACTION_GROUP_ID`.
const ENTRY_POINT: &str = "EditorTabsEntryPoint";

/// What `JBTabsImpl` keeps of the pointer and the scroll bar for a group's tabs.
#[derive(Default)]
pub(super) struct TabsActivity {
    /// `isMouseInsideTabsArea`.
    inside: bool,
    /// `ScrollBarActivityTracker.isRecentlyActive`, until its alarm.
    recent: bool,
    alarm: Option<gpui::Task<()>>,
    /// `EditorTabs.isActive`.
    active: bool,
    /// How far the last layout was scrolled, and whether the bar's thumb was being dragged then.
    offset: f32,
    adjusting: bool,
    model: tab_layout::ScrollModel,
    /// The rows' or the column's bounds in the window, and whether the tabs don't fit there.
    bounds: Bounds<Pixels>,
    overflows: bool,
    /// The popup with the hidden tabs.
    list: Option<PopupWindow>,
    /// `JBTabsImpl.scrollBarOn`.
    shows_bar: bool,
}

impl TabsActivity {
    /// `doSetSelected`: the pointer doesn't keep a tab that was just selected out of view.
    pub fn selected(&mut self) {
        self.inside = false;
    }

    /// `toggleScrollBar`.
    fn toggle_bar(&mut self, bar: &TabsScrollBar, on: bool, cx: &mut App) {
        if std::mem::replace(&mut self.shows_bar, on) != on {
            TabsScrollBar::toggle(bar.bar(), on, cx);
        }
    }

    /// `isInsideTabsArea`, with a point over the group.
    fn is_beside(&self, position: Point<Pixels>, options: &TabOptions) -> bool {
        match (options.vertical(), options.after()) {
            (false, false) => position.y <= self.bounds.bottom(),
            (false, true) => position.y >= self.bounds.top(),
            (true, false) => position.x <= self.bounds.right(),
            (true, true) => position.x >= self.bounds.left(),
        }
    }

    /// `setRecentlyActive`: the labels stay where they were scrolled to for a while.
    fn set_recently_active(&mut self, side: usize, cx: &mut Context<EditorArea>) {
        self.recent = true;
        self.alarm = Some(cx.spawn(async move |area, cx| {
            cx.background_executor().timer(tab_layout::RELAYOUT_DELAY).await;
            let _ = area.update(cx, |area, cx| {
                if let Some(activity) = area.groups.activity.get_mut(&side) {
                    activity.recent = false;
                    cx.notify();
                }
            });
        }));
    }
}

/// `JBTabsImpl.getActionsInsets`, off the right side and off the ends.
struct ButtonInsets {
    insets: gpui::Edges<Pixels>,
    right: Pixels,
}

impl ButtonInsets {
    fn new(options: &TabOptions, theme: &jolt_ui::Theme) -> Self {
        if !options.vertical() {
            // `centerEntryPointToolbarPosition` moves them 2 px right.
            let insets = editor_tabs::actions_insets(theme);
            return Self { insets, right: insets.right - px(2.) };
        }
        let insets = editor_tabs::side_actions_insets(theme);
        // `Left.getEntryPointRect` leaves out the line's pixel.
        Self { insets, right: insets.right + if options.after() { px(0.) } else { px(1.) } }
    }
}

const BUTTON_WIDTH: Pixels = px(jolt_ui::action_toolbar::BUTTON_WIDTH);
const BUTTON_HEIGHT: Pixels = px(jolt_ui::action_toolbar::BUTTON_HEIGHT);

/// The button of a tab (`CloseTab.getIcon`): a cross, or the pin of a pinned tab, with a dot while its file has changes to save.
#[derive(Clone, Copy)]
pub(super) struct TabButton {
    pinned: bool,
    dirty: bool,
    /// `UISettings.showCloseButton`.
    closes: bool,
}

impl EditorTab {
    /// `CloseTab.isModified`: whether its button shows that it has changes to save.
    fn is_marked(&self, options: &TabOptions) -> bool {
        options.mark_modified && self.dirty()
    }
}

impl TabButton {
    pub fn of(tab: &EditorTab, options: &TabOptions) -> Option<Self> {
        let button = Self { pinned: tab.pinned, dirty: tab.is_marked(options), closes: !tab.pinned && options.close != 2 };
        (button.closes || button.is_kept()).then_some(button)
    }

    /// Whether it shows on a tab that is neither selected nor hovered.
    pub fn is_kept(self) -> bool {
        self.pinned || self.dirty
    }

    /// What it does (`CloseTab.update`), if anything, with the button placed as in `TabOptions::close`.
    pub fn tooltip(self, place: usize, cx: &App) -> Option<SharedString> {
        let message = |key, args: &[&str]| ActionTexts::message("messages.IdeBundle", key, args, cx);
        if self.pinned {
            return message("action.unpin.tab", &[]).map(|text| text.replace('_', "").into());
        }
        if place == 2 {
            return None;
        }
        // `KeymapUtil.createTooltipText`: without the text's last periods, and with the shortcut.
        let text = message("action.presentation.EditorTabbedContainer.text", &[if cfg!(target_os = "macos") { "⌥" } else { "Alt+" }])?;
        let text = text.trim_end_matches('.');
        Some(match jolt_ui::popup_menu::ActionShortcuts::text("CloseContent", cx) {
            Some(shortcut) => format!("{text} ({shortcut})").into(),
            None => text.to_owned().into(),
        })
    }

    /// Its icon, which changes with a `hover` of the button.
    pub fn render(self, hover: impl Into<Hover>, cx: &App) -> gpui::Div {
        let hover = hover.into();
        let theme = cx.theme();
        let size = px(16.);
        let dot = self.dirty.then(|| {
            let diameter = px(6.);
            let (left, top) = if self.pinned {
                // `CloseTab.BadgeDotProvider` centers the pin's badge at (0.7, 0.2).
                (size * 0.7 - diameter / 2., size * 0.2 - diameter / 2.)
            } else {
                // `CloseTab.DotIcon`: an icon of 13 with the dot 3.5 from its edges. `CenteredIcon` rounds half of its size down.
                let start = size / 2. - (px(13.) / 2.).floor() + px(3.5);
                (start, start)
            };
            div()
                .absolute()
                .size(diameter)
                .rounded_full()
                .left(left)
                .top(top)
                .bg(theme.color_or("IconBadge.infoBackground", if theme.is_dark() { 0x548AF7 } else { 0x588CF3 }))
                .when(self.closes, |dot| hover.clone().style(dot, |s| s.invisible()))
        });
        let cross = (self.closes && !self.dirty)
            .then(|| hover.clone().style(div().absolute(), |s| s.invisible()).child(icon(general::CLOSE_SMALL)));
        let hovered = self
            .closes
            .then(|| hover.clone().style(div().absolute().invisible(), |s| s.visible()).child(icon(general::CLOSE_SMALL_HOVERED)));
        div()
            .relative()
            .size(size)
            .flex()
            .items_center()
            .justify_center()
            .children(self.pinned.then(|| icon("expui/general/pin.svg")))
            .children(dot)
            .children(cross)
            .children(hovered)
    }
}

/// What a file type's icon stands for (`IconDescriptionBundle`), for the few that have a text.
fn icon_description(icon: &str, cx: &App) -> Option<SharedString> {
    let name = icon.strip_prefix("expui/")?.strip_suffix(".svg")?.replace('/', ".");
    ActionTexts::message("messages.IdeBundle", &format!("icon.{name}.tooltip"), &[], cx)
}

/// A label of a group: a tab's, or the one that shows where a dragged tab would go (`JBTabsImpl.dropInfo`).
pub(super) struct StripLabel {
    /// The tab's place in the area's list.
    pub tab: Option<usize>,
    pub geometry: TabGeometry,
}

/// A group's labels where they are laid out, along the axis of the row from the start of the tabs.
pub(super) struct Strip {
    pub layout: TabsLayout,
    pub labels: Vec<StripLabel>,
    pub places: Vec<Option<Place>>,
    /// In the window.
    bounds: Bounds<Pixels>,
    /// Whether they are below the editor.
    after: bool,
}

impl Strip {
    pub fn label_of(&self, tab: usize) -> Option<usize> {
        self.labels.iter().position(|label| label.tab == Some(tab))
    }

    /// The width given to a label of a row that is cut off.
    pub fn given(&self, place: &std::ops::Range<f32>, geometry: &TabGeometry) -> Option<Pixels> {
        let width = px(place.end - place.start);
        (width < geometry.width).then_some(width)
    }

    /// Where a point of the window is.
    pub fn along(&self, position: Point<Pixels>) -> f32 {
        let by = position - self.bounds.origin;
        if self.layout.vertical() { (by.y + editor_tabs::TOP_BORDER).into() } else { by.x.into() }
    }

    /// Where it is from the top of the rows.
    pub fn across(&self, position: Point<Pixels>) -> f32 {
        (position.y - self.bounds.origin.y).into()
    }

    /// How high a row is.
    pub fn row_height(&self) -> f32 {
        self.labels.first().map_or(0., |label| label.geometry.height.into())
    }

    /// `MultiRowLayout.getRowY`: where a row is from the top of all. The first one is next to the frame's edge.
    pub fn row_y(&self, row: usize) -> f32 {
        let height = self.row_height();
        if self.after { f32::from(self.bounds.size.height) - (row + 1) as f32 * height } else { row as f32 * height }
    }

    /// `ScreenUtil.moveToFit` in `LayoutPassInfo.getHeaderRectangle`: where a label that goes to `start` stays among the
    /// others, or before the end of the row.
    pub fn fit(&self, start: f32, length: f32) -> f32 {
        if matches!(self.layout, TabsLayout::Rows(_)) {
            return start.min(self.layout.room() - length).max(0.);
        }
        let first = self.places.first().and_then(Option::as_ref).map_or(0., |place| place.along.start);
        let last = self.places.iter().flatten().next_back().map_or(0., |place| place.along.end);
        let end = if self.layout.vertical() { last } else { self.layout.room() };
        start.min(end - length).max(first)
    }

    /// The same across the rows.
    pub fn fit_across(&self, top: f32) -> f32 {
        let height = self.row_height();
        top.min((self.layout.row_count() as f32 - 1.) * height).max(0.)
    }

    /// `SingleRowLayoutStrategy.isDragOut`: whether a label that ends at `end` leaves its row, dragged by `by`, or its column,
    /// `width` wide.
    pub fn is_drag_out(&self, end: f32, by: Point<Pixels>, width: Pixels) -> bool {
        if let TabsLayout::Rows(rows) = &self.layout {
            // `MultiRowLayout.isDragOut`.
            return f32::from(by.y.abs()) > rows.count() as f32 * self.row_height() * tab_drag::OUT_RATIO;
        }
        // `Vertical.isDragOut` looks at the motion across the column here as well.
        if end + f32::from(by.x) < 0. || end > self.layout.room() {
            return true;
        }
        let (aside, size) = if self.layout.vertical() { (by.x, width) } else { (by.y, px(self.row_height())) };
        aside.abs() > size * tab_drag::OUT_RATIO
    }

    /// `JBTabsImpl.getDropIndexFor`: before which tab, not counting the label for the dragged one, a drop at a point goes.
    pub fn drop_index(&self, position: Point<Pixels>, column_width: Pixels) -> Option<usize> {
        let tabs = self.labels.iter().filter(|label| label.tab.is_some()).count();
        let target = self.labels.iter().position(|label| label.tab.is_none());
        if matches!(self.layout, TabsLayout::Rows(_)) {
            let (at, across) = (self.along(position), self.across(position));
            // `MultiRowLayout.getDropIndexFor`: beside the rows, but not far, is in them.
            let label = [0., DROP_TOLERANCE, -DROP_TOLERANCE].into_iter().find_map(|by| self.label_in_rows(at, across + by));
            return match label {
                Some(label) => Some(if target.is_some_and(|target| target < label) { label - 1 } else { label }),
                None => self.is_after_last(at, across).then_some(tabs),
            };
        }
        let at = self.along(position);
        let by = position - self.bounds.origin;
        // `adjustDropPoint`: beside the row, but not far, is in it.
        let height = px(self.row_height());
        let (across, size) = if self.layout.vertical() { (by.x, column_width) } else { (by.y, height) };
        let tolerance = px(DROP_TOLERANCE);
        if across >= -tolerance && across <= size + tolerance {
            let is_there = |place: &Option<Place>| place.as_ref().is_some_and(|place| place.along.contains(&at));
            if let Some(label) = self.places.iter().position(is_there) {
                return Some(if target.is_some_and(|target| target < label) { label - 1 } else { label });
            }
        }
        // `isAfterLastTab`: in the rest of the row, but not over its buttons.
        let last = self.labels.iter().rposition(|label| label.tab.is_some())?;
        let end = self.places[last].as_ref()?.along.end;
        let room = self.layout.room();
        let buttons = if self.layout.more().is_some() { 2. * f32::from(BUTTON_WIDTH) } else { BUTTON_WIDTH.into() };
        let over_buttons = if self.layout.vertical() {
            let bottom = room - self.layout.actions().1;
            at >= bottom - f32::from(BUTTON_HEIGHT) && at < bottom && f32::from(column_width - by.x) <= buttons
        } else {
            let right = room - self.layout.actions().1;
            at >= right - buttons && at < right && across >= px(0.) && across < size
        };
        let is_beside = across >= -tolerance && across < size + tolerance;
        (!over_buttons && at >= end && at < room && is_beside).then_some(tabs)
    }

    /// `MultiRowLayout.doGetDropIndexFor`: the label at a point, or the one that a tab dropped between two or behind a row goes
    /// before.
    fn label_in_rows(&self, at: f32, across: f32) -> Option<usize> {
        let height = self.row_height();
        let places: Vec<_> = self.places.iter().flatten().collect();
        let top = |place: &Place| self.row_y(place.row);
        let is_there = |place: &&Place| place.along.contains(&at) && (top(place)..top(place) + height).contains(&across);
        if let Some(label) = places.iter().position(is_there) {
            return Some(label);
        }
        if self.is_over_button(at, across) {
            return None;
        }
        let next = |(label, pair): (usize, &[&Place])| {
            let [first, second] = pair else { return None };
            let is_between = first.along.end < at && second.along.start > at && top(first) < across && top(second) + height > across;
            let is_behind = first.row != second.row && (top(first)..=top(first) + height).contains(&across) && first.along.end <= at;
            if is_between { Some(label) } else { is_behind.then_some(label + 1) }
        };
        let is_inside = (0. ..self.layout.row_count() as f32 * height).contains(&across);
        places.windows(2).enumerate().filter(|_| is_inside).find_map(next)
    }

    /// Whether a point is where a button of the rows is (`entryPointRect`, `moreRect`).
    fn is_over_button(&self, at: f32, across: f32) -> bool {
        let (height, right) = (self.row_height(), self.layout.room() - self.layout.actions().1);
        let is_in = |row: usize, buttons: std::ops::Range<f32>| {
            let top = self.row_y(row);
            (top..top + height).contains(&across) && buttons.contains(&at)
        };
        let width = f32::from(BUTTON_WIDTH);
        let more = self.layout.more().is_some_and(|row| {
            let right = if row == 0 { right - width } else { right };
            is_in(row, right - width..right)
        });
        more || is_in(0, right - width..right)
    }

    /// `JBTabsImpl.isAfterLastTab`, in rows.
    fn is_after_last(&self, at: f32, across: f32) -> bool {
        let last = self.labels.iter().rposition(|label| label.tab.is_some()).and_then(|last| self.places[last].as_ref());
        let Some(last) = last.filter(|last| !last.along.is_empty()) else { return false };
        let top = self.row_y(last.row);
        let rows = top - DROP_TOLERANCE..top + self.row_height() + DROP_TOLERANCE;
        !self.is_over_button(at, across) && at >= last.along.end && at < self.layout.room() && rows.contains(&across)
    }
}

/// Gives the labels in a row that is squeezed the insets that they have there.
fn squeeze_labels(labels: &mut [StripLabel], places: &[Option<Place>]) {
    for (label, place) in labels.iter_mut().zip(places) {
        if let Some(insets) = place.as_ref().and_then(|place| place.insets) {
            label.geometry = label.geometry.clone().squeezed(insets);
        }
    }
}

impl EditorArea {
    /// The `HoverListener` of the tabs, during a drag: shows the scroll bar of the group whose tabs are at a point, and hides that of
    /// the one the pointer was `over`. Returns the group there.
    pub(super) fn drag_over_tabs(
        &mut self,
        over: Option<usize>,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let options = TabOptions::get(cx);
        let mut panes = self.groups.panes.iter().filter(|(side, _)| self.groups.is_in(**side, window));
        let now = panes.find(|(_, pane)| pane.get().contains(&position)).map(|(&side, _)| side);
        for side in over.filter(|_| over != now).into_iter().chain(now) {
            let Some(bar) = self.groups.bars.get(&side) else { continue };
            let activity = self.groups.activity.entry(side).or_default();
            let on = now == Some(side) && activity.is_beside(position, &options);
            activity.toggle_bar(bar, on, cx);
        }
        now
    }

    /// After a drag, which leaves the tabs thinking that the pointer is where it was before (`addMouseMotionAwtListener`).
    pub(super) fn point_at_tabs(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let sides: Vec<_> = self.groups.bars.keys().copied().filter(|&side| self.groups.is_in(side, window)).collect();
        for side in sides {
            let Some(bar) = self.groups.bars.get(&side) else { continue };
            let activity = self.groups.activity.entry(side).or_default();
            let inside = activity.bounds.contains(&position);
            if activity.inside != inside {
                (activity.inside, activity.alarm) = (inside, None);
                if !inside {
                    activity.set_recently_active(side, cx);
                }
            }
            activity.toggle_bar(bar, inside, cx);
        }
    }

    /// A tab's tooltip (`TabLabel.getToolTipText`): what its icon stands for over that, else the file's path
    /// (`FileEditorManagerImpl.getFileTooltipText`). The button at `button` has its own.
    pub(super) fn tab_tooltip(
        &self,
        tab: &EditorTab,
        name: &str,
        geometry: &TabGeometry,
        text_end: Pixels,
        button: Option<std::ops::Range<Pixels>>,
        cx: &App,
    ) -> jolt_ui::help_tooltip::HelpTooltip {
        let options = TabOptions::get(cx);
        // `DiffEditorTabTitleProvider`: a comparison has its title.
        let path = match tab.is_diff() {
            true => name.to_owned(),
            false => crate::search_everywhere::user_home_relative(&self.root.join(tab.file_path())),
        };
        let preview =
            tab.preview.then(|| ActionTexts::message("messages.LangBundle", "preview.editor.tab.tooltip.text", &[], cx)).flatten();
        let path = SharedString::from(preview.map_or(path.clone(), |preview| format!("{preview} {path}")));
        let path = Some(path).filter(|_| options.tooltips);
        // `SimpleColoredComponent.findFragmentAt`: the icon with its gap, and all before the name's component. Not where little
        // more than the icon shows.
        let icon_width = TabGeometry::ICON_SIZE;
        let shows_icon = options.icons && (!options.tooltips || text_end - geometry.icon_x >= icon_width * 2.);
        let icon_end = geometry.icon_x + icon_width + editor_tabs::ICON_TEXT_GAP;
        let icon_text = icon_description(tab.icon, cx).filter(|_| shows_icon);
        jolt_ui::help_tooltip::HelpTooltip::by_place(move |place, _| {
            if button.as_ref().is_some_and(|button| button.contains(&place.x)) {
                return None;
            }
            icon_text.clone().filter(|_| place.x < icon_end).or_else(|| path.clone())
        })
    }

    /// The groups that have tabs.
    pub(super) fn sides(&self) -> std::collections::BTreeSet<usize> {
        self.tabs.iter().flat_map(|tab| std::iter::once(tab.side).chain(tab.mirrors.keys().copied())).collect()
    }

    /// `JBTabsImpl.groupPinnedFirst` in each group.
    pub(super) fn keep_pinned_first(&mut self) {
        for side in self.sides() {
            let places: Vec<_> = (0..self.tabs.len()).filter(|&index| self.tabs[index].in_side(side)).collect();
            let pinned: Vec<_> = places.iter().map(|&index| self.tabs[index].pinned).collect();
            for (first, pinned) in tab_layout::pinned_first(&pinned) {
                let (first, pinned) = (places[first], places[pinned]);
                self.tabs.swap(first, pinned);
                self.active = self.active.map(|active| match active {
                    _ if active == first => pinned,
                    _ if active == pinned => first,
                    _ => active,
                });
            }
        }
    }

    /// The labels of a group.
    fn labels(&self, side: usize, window: &Window, cx: &App) -> Vec<StripLabel> {
        let (tabs, options) = (self.members(side, cx), TabOptions::get(cx));
        let geometry = |index: usize, kind| TabGeometry::new(&self.tab_title(index, cx), kind, window, cx);
        let label = |&index: &usize| {
            let tab = &self.tabs[index];
            let kind = TabKind::Strip { preview: tab.preview, pinned: tab.pinned, dirty: tab.is_marked(&options) };
            StripLabel { tab: Some(index), geometry: geometry(index, kind) }
        };
        let mut labels: Vec<_> = tabs.iter().map(label).collect();
        let dragged = self.groups.dragged.as_ref().and_then(|drag| self.tabs.iter().position(|tab| tab.path == drag.path()));
        if let Some(target) = self.groups.target.filter(|target| target.side == side)
            && let Some(dragged) = dragged
            && let Some(place) = target.label(tabs.len(), tabs.iter().position(|&tab| tab == dragged))
        {
            labels.insert(place, StripLabel { tab: None, geometry: geometry(dragged, TabKind::Drop) });
        }
        labels
    }

    /// The labels of a group where they were last laid out.
    pub(super) fn strip(&self, side: usize, window: &Window, cx: &App) -> Option<Strip> {
        let activity = self.groups.activity.get(&side)?;
        let mut labels = self.labels(side, window, cx);
        let layout = self.tabs_layout(&labels, activity.bounds.size, cx);
        let places = layout.places(activity.offset);
        squeeze_labels(&mut labels, &places);
        Some(Strip { layout, labels, places, bounds: activity.bounds, after: TabOptions::get(cx).after() })
    }

    /// For the debug port: each group's labels, those on top first, as `NAME@START+LENGTH`, the start along the row in the window,
    /// with `/ROW` in another row than the first. `drop` is the one for a dragged tab.
    pub(crate) fn describe_labels(&self, window: &Window, cx: &App) -> String {
        let describe = |side: usize| {
            let strip = self.strip(side, window, cx)?;
            let origin: f32 =
                if strip.layout.vertical() { strip.bounds.origin.y - editor_tabs::TOP_BORDER } else { strip.bounds.origin.x }.into();
            let along = self.groups.dragged.as_ref().and_then(|drag| drag.label(side));
            let mut labels: Vec<_> = strip
                .labels
                .iter()
                .zip(&strip.places)
                .filter_map(|(label, place)| {
                    let Place { row, along: place, .. } = place.as_ref()?;
                    let row = if *row > 0 { format!("/{row}") } else { String::new() };
                    let Some(tab) = label.tab.map(|tab| &self.tabs[tab]) else {
                        return Some((i64::MIN, format!("drop@{}+{}{row}", origin + place.start, place.end - place.start)));
                    };
                    let moved = along.filter(|(path, _)| *path == tab.path).and_then(|(_, start)| start);
                    let start = moved.unwrap_or(place.start);
                    Some((tab.order, format!("{}@{}+{}{row}", tab.name, origin + start, place.end - place.start)))
                })
                .collect();
            labels.sort_by_key(|(order, _)| std::cmp::Reverse(*order));
            Some(labels.into_iter().map(|(_, label)| label).collect::<Vec<_>>().join(" "))
        };
        self.groups.panes.keys().filter_map(|&side| describe(side)).collect::<Vec<_>>().join("\n")
    }

    /// `JBTabsImpl.getMinimumSize`: the least room for a group with its tabs. The editors ask for none (a banner would).
    pub(super) fn minimum_size(&self, side: usize, window: &Window, cx: &App) -> gpui::Size<Pixels> {
        let labels = self.labels(side, window, cx);
        let border = editor_tabs::TOP_BORDER;
        let height = labels.first().map_or(px(0.), |label| TabGeometry::preferred_height(&label.geometry.insets));
        // `computeHeaderPreferredSize`: of a row with one tab, or of a column as wide as the widest; then `layoutInsets` on top, and
        // a pixel more each way.
        let mut widths = labels.iter().map(|label| label.geometry.width);
        let (width, height) = if TabOptions::get(cx).vertical() {
            (widths.fold(px(0.), Pixels::max) + border, height)
        } else {
            (widths.next().unwrap_or_default(), height + border)
        };
        gpui::size(width + px(1.), height + border + px(1.))
    }

    /// How wide the column of tabs at a side is: as wide as the widest, up to a limit that the divider beside them sets.
    pub(super) fn column_width(&self, side: usize, labels: &[StripLabel]) -> Pixels {
        let limit = self.groups.tab_limits.get(&side).map_or(editor_tabs::SIDE_TABS_LIMIT, |limit| px(*limit));
        let tabs = labels.iter().filter(|label| label.tab.is_some());
        tabs.map(|label| label.geometry.width).fold(px(0.), Pixels::max).min(limit)
    }

    /// The labels' layout in `size`, which leaves out the border on top of a column (`JBEditorTabsBorder.effectiveBorder`); it
    /// counts as in `JBTabsImpl`, from that border.
    fn tabs_layout(&self, labels: &[StripLabel], size: gpui::Size<Pixels>, cx: &App) -> TabsLayout {
        let (theme, options) = (cx.theme(), TabOptions::get(cx));
        let insets = ButtonInsets::new(&options, theme).insets;
        let vertical = options.vertical();
        let border = f32::from(editor_tabs::TOP_BORDER);
        let length = |tab: &TabGeometry| f32::from(if vertical { tab.height } else { tab.width });
        // `EditorTabs.createRowLayout`.
        if !vertical && (!options.one_row || options.pinned_apart || !options.scroll) {
            let label = |label: &StripLabel| RowLabel {
                length: length(&label.geometry),
                insets: label.geometry.tab_insets(),
                pinned: label.tab.is_some_and(|tab| self.tabs[tab].pinned),
                is_target: label.tab.is_none(),
            };
            let arrangement = match (options.one_row, options.scroll) {
                (false, _) => Arrangement::Wrapped,
                (true, true) => Arrangement::Scrolled,
                (true, false) => Arrangement::Squeezed,
            };
            return TabsLayout::Rows(Rows {
                arrangement,
                pinned_apart: options.pinned_apart,
                room: size.width.into(),
                actions: (insets.left.into(), insets.right.into()),
                labels: labels.iter().map(label).collect(),
            });
        }
        let labels = labels.iter().map(|label| length(&label.geometry)).collect();
        if vertical {
            let start = border + f32::from(editor_tabs::side_tabs_top_inset(theme));
            let actions = (insets.top.into(), insets.bottom.into());
            return TabsLayout::Single(SingleRow { vertical, room: f32::from(size.height) + border, start, actions, labels });
        }
        let start = editor_tabs::FIRST_TAB_OFFSET.into();
        let actions = (insets.left.into(), insets.right.into());
        TabsLayout::Single(SingleRow { vertical, room: size.width.into(), start, actions, labels })
    }

    /// The tabs of a group: the labels, the buttons and the border lines of `JBEditorTabsBorder`.
    pub(super) fn render_tabs(&self, side: usize, window: &Window, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (theme, options) = (cx.theme(), TabOptions::get(cx));
        let active = window.is_window_active()
            && (self.groups.floating.contains_key(&side) || (side == self.side() && self.focus_handle.contains_focused(window, cx)));
        let labels = self.labels(side, window, cx);
        let border = editor_tabs::TOP_BORDER;
        let color = editor_tabs::under_tabs_border_color(theme);
        let place = div().absolute().left_0().right_0().bottom_0();
        let tabs = div().id("editor-tabs").relative().flex_none();
        let (tabs, lines, place) = if options.vertical() {
            let line = div().absolute().bg(color).top_0().bottom_0().w(border);
            let line = if options.after() { line.left_0() } else { line.right_0() };
            (tabs.h_full().w(self.column_width(side, &labels)), line, place.top_0())
        } else {
            let below = options.after();
            let row_height = editor_tabs::row_height(theme);
            // Above the editor the row holds the top border too (`JBEditorTabsBorder.effectiveBorder`).
            let top = if below { px(0.) } else { border };
            // `JBEditorTabsBorder.paintBorder`: a line under each row of labels, at the rows' height plus the first label's
            // y less the thickness, or on top of a row below the editor. The one under the last row is left out over a banner, whose
            // editor has a border of its own, and over a find bar, unless breadcrumbs are above the editors
            // (`EditorTabbedContainer.shouldPaintBottomBorder`, `shouldPaintEditorTabsBottomBorder`).
            let is_covered = self.selected(side).and_then(|index| self.tabs.get(index)).is_some_and(|tab| {
                let content = tab.mirrors.get(&side).filter(|_| tab.side != side).unwrap_or(&tab.content);
                let has_find_bar = matches!(content, TabContent::Editor(editor) if editor.read(cx).has_search_bar());
                self.has_banner(tab, cx) || has_find_bar && !super::breadcrumbs::are_above(cx)
            });
            let lines = canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let rows = ((bounds.size.height - top) / row_height).round() as usize;
                    let rows = if below { 0..rows } else { 1..rows + usize::from(!is_covered) };
                    for row in rows {
                        let origin = bounds.origin + point(px(0.), row_height * row as f32);
                        window.paint_quad(gpui::fill(Bounds::new(origin, gpui::size(bounds.size.width, border)), color));
                    }
                },
            );
            let layout = self.tabs_layout(&labels, Default::default(), cx);
            let height = height_for_width(move |width| top + row_height * layout.row_count_in(width.into()) as f32);
            (tabs.w_full().child(height), div().absolute().size_full().top_0().left_0().child(lines.size_full()), place.top(top))
        };
        let owner = cx.weak_entity();
        let labels = with_allocation(move |bounds, _, cx| {
            let labels = owner.update(cx, |area, cx| area.render_labels(side, labels, active, bounds, cx));
            labels.unwrap_or_else(|_| gpui::Empty.into_any_element())
        });
        let Some(bar) = self.groups.bars.get(&side) else { return tabs };
        // `getScrollBarBounds`.
        let track = match (options.vertical(), options.after()) {
            (true, true) => bar.track().top(-border).bottom_0().right_0(),
            (true, false) => bar.track().top(-border).bottom_0().right(border),
            (false, false) => bar.track().top(border).left_0().right_0(),
            (false, true) => bar.track().bottom_0().left_0().right_0(),
        };
        tabs.child(place.child(labels))
            .child(lines)
            // `TabLayout.isWithScrollBar`.
            .children(options.scrolls().then_some(track))
            // The listener of `EditorTabbedContainer`, beside the tabs.
            .when(!self.groups.floating.contains_key(&side), |tabs| {
                tabs.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|area, event: &gpui::MouseDownEvent, _, _| {
                        area.groups.pressed_beside_tabs = !area.tab_bounds.borrow().values().any(|tab| tab.contains(&event.position));
                    }),
                )
                .on_click(cx.listener(|area, event: &gpui::ClickEvent, _, cx| {
                    let on_tab = area.tab_bounds.borrow().values().any(|tab| tab.contains(&event.position()));
                    if area.groups.pressed_beside_tabs && event.click_count() == 2 && !event.is_right_click() && !on_tab {
                        area.double_click_tabs(None, cx);
                    }
                }))
            })
            // `addMouseMotionAwtListener`: a motion tells that the pointer is over the tabs, but not one of a drag.
            .on_mouse_move(cx.listener(move |area, event: &gpui::MouseMoveEvent, _, _| {
                let activity = area.groups.activity.entry(side).or_default();
                if !activity.inside && !event.dragging() {
                    (activity.inside, activity.alarm) = (true, None);
                }
            }))
            .on_hover(cx.listener(move |area, over: &bool, _, cx| {
                // GPUI hovers nothing during a drag; `drag_over_tabs` tells where a dragged tab is.
                if cx.has_active_drag() || area.groups.dragged.as_ref().is_some_and(|drag| drag.has_started()) {
                    return;
                }
                let Some(bar) = area.groups.bars.get(&side) else { return };
                let activity = area.groups.activity.entry(side).or_default();
                activity.toggle_bar(bar, *over, cx);
                if !over {
                    activity.inside = false;
                    activity.set_recently_active(side, cx);
                }
            }))
    }

    /// How far the labels are scrolled now (`ScrollableSingleRowLayout.recomputeToLayout`): to the selected one, unless the
    /// pointer is over them or they were scrolled by hand a moment ago.
    fn scroll_tabs(&mut self, side: usize, layout: &TabsLayout, labels: &[StripLabel], active: bool, cx: &mut Context<Self>) -> f32 {
        let selected = self.selected(side).and_then(|selected| labels.iter().position(|label| label.tab == Some(selected)));
        let is_adjusting = self.groups.bars.get(&side).is_some_and(|bar| bar.bar().read(cx).is_adjusting());
        let handle = self.groups.scroll.entry(side).or_default().clone();
        let activity = self.groups.activity.entry(side).or_default();
        let current = -f32::from(if layout.vertical() { handle.offset().y } else { handle.offset().x });
        // `EditorTabs.checkActive`.
        if activity.active != active {
            (activity.active, activity.recent, activity.alarm) = (active, false, None);
        }
        // `updateTabsOffsetFromScrollBar`.
        if !is_adjusting && (current != activity.offset || activity.adjusting) {
            activity.set_recently_active(side, cx);
        }
        activity.adjusting = is_adjusting;
        let mut offset = current.clamp(0., if is_adjusting { layout.most() } else { layout.layout_most() });
        if !activity.inside
            && !activity.recent
            && !is_adjusting
            && let Some(selected) = selected
        {
            offset = layout.scrolled_to(selected, offset);
        }
        if is_adjusting {
            activity.model.value = offset;
        } else {
            offset = activity.model.update(layout, offset);
        }
        activity.offset = offset;
        if offset != current {
            let along = px(-offset);
            handle.set_offset(if layout.vertical() { point(px(0.), along) } else { point(along, px(0.)) });
        }
        offset
    }

    /// Lays a group's labels out as they are now, between two changes of them: that limits how far they are scrolled.
    pub(super) fn settle_labels(&mut self, side: usize, window: &Window, cx: &mut Context<Self>) {
        let Some(strip) = self.strip(side, window, cx) else { return };
        let active = self.groups.activity.get(&side).is_some_and(|activity| activity.active);
        self.scroll_tabs(side, &strip.layout, &strip.labels, active, cx);
    }

    /// The labels, as many as fit in `bounds`, and the buttons beside them.
    fn render_labels(
        &mut self,
        side: usize,
        mut labels: Vec<StripLabel>,
        active: bool,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let options = TabOptions::get(cx);
        let vertical = options.vertical();
        let layout = self.tabs_layout(&labels, bounds.size, cx);
        let offset = self.scroll_tabs(side, &layout, &labels, active, cx);
        let places = layout.places(offset);
        squeeze_labels(&mut labels, &places);
        let more = layout.more();
        let overflows = more.is_some();
        let activity = self.groups.activity.entry(side).or_default();
        (activity.bounds, activity.overflows) = (bounds, overflows);
        if let Some(bar) = self.groups.bars.get(&side) {
            let tab_layout::ScrollModel { maximum, value, extent } = activity.model;
            let range = ScrollRange { content: px(maximum), viewport: px(extent), offset: px(value) };
            let is_changed = bar.bar().read(cx).range().replace(range) != range;
            // `updateTabsOffsetFromScrollBar`.
            if is_changed && !activity.adjusting {
                activity.toggle_bar(bar, activity.inside, cx);
            }
        }
        self.tab_bounds.borrow_mut().retain(|(_, group), _| *group != side);
        let size = bounds.size;
        let border = editor_tabs::TOP_BORDER;
        let ButtonInsets { insets, right } = ButtonInsets::new(&options, cx.theme());
        // `Vertical.getLayoutRec`: a tab in a column that reaches the buttons by more than that ends before them.
        let buttons = if overflows { BUTTON_WIDTH * 2. } else { BUTTON_WIDTH };
        let button_top = size.height - BUTTON_HEIGHT - insets.bottom;
        // A tab that is dragged along the row shows where it is instead of in its place (`moveDraggedTabLabel`), and stays the
        // hovered one.
        let dragged = self.groups.dragged.as_ref().and_then(|drag| drag.label(side));
        let dragged = dragged.and_then(|(path, start)| {
            let label = labels.iter().position(|label| label.tab.is_some_and(|tab| self.tabs[tab].path == path))?;
            Some((label, start))
        });
        let row_height = if vertical { size.height } else { editor_tabs::row_height(cx.theme()) };
        // `MultiRowLayout.getRowY`.
        let row_y = |row: usize| if options.after() { size.height - row_height * (row + 1) as f32 } else { row_height * row as f32 };
        let mut shown = vec![];
        for (label, (place, StripLabel { tab, geometry })) in places.into_iter().zip(labels).enumerate() {
            let Some(Place { row, along: place, .. }) = place.filter(|place| !place.along.is_empty()) else { continue };
            let (start, end) = (px(place.start), px(place.end));
            let given = if vertical {
                let shared = (end - border).min(button_top + BUTTON_HEIGHT) - (start - border).max(button_top);
                Some(if shared > geometry.height * 0.4 { size.width - right - buttons - insets.left } else { size.width })
            } else {
                (end - start < geometry.width).then_some(end - start)
            };
            let (start, hover) = match dragged {
                None => (start, None),
                Some((dragged, moved)) if dragged == label => (moved.map_or(start, px), Some(Hover::Shown)),
                Some(_) => (start, Some(Hover::Hidden)),
            };
            let (element, stacking) = match tab {
                Some(index) => {
                    let before = (-start).max(px(0.));
                    (self.render_tab(index, side, geometry, given, before, active, hover, cx), self.tabs[index].order)
                }
                // It was added last (`startDropOver`).
                None => {
                    let height = if vertical { geometry.height } else { row_height };
                    (self.render_drop_label(gpui::size(given.unwrap_or(geometry.width), height), cx), i64::MIN)
                }
            };
            let position = div().absolute();
            let position = if vertical {
                position.left_0().top(start + px(offset) - border)
            } else {
                position.top(row_y(row)).left(start + px(offset))
            };
            shown.push((stacking, position.child(element)));
        }
        shown.sort_by_key(|(stacking, _)| *stacking);
        let labels = shown.into_iter().map(|(_, label)| label);
        let handle = self.groups.scroll.entry(side).or_default();
        let strip = div().id("editor-tab-labels").absolute().top_0().left_0().track_scroll(handle);
        let content = div().flex_none().relative().children(labels);
        let most = px(layout.most().max(offset));
        let strip = if vertical {
            strip.right_0().bottom_0().overflow_y_scroll().child(content.w_full().h(size.height + most))
        } else {
            // `layoutLabels` cuts them off where the buttons start, but a dragged one goes on below the buttons.
            strip.bottom_0().right_0().overflow_x_scroll().child(content.h_full().w(size.width + most))
        };
        // `getEntryPointRect`, `getMoreRect`.
        let centered = ((row_height - BUTTON_HEIGHT) / 2.).floor();
        let button = |right: Pixels, row: usize| {
            let button = div().absolute().right(right);
            if vertical { button.bottom(insets.bottom) } else { button.top(row_y(row) + centered) }
        };
        // Beside the other button, or at the end of another row.
        let list = more.map(|row| button(if row == 0 { right + BUTTON_WIDTH } else { right }, row));
        div()
            .relative()
            .size_full()
            .child(strip)
            .children(list.map(|list| list.child(self.list_button(side, cx))))
            .child(button(right, 0).child(self.entry_point(side, cx)))
            .into_any_element()
    }

    /// The label that shows where a dragged tab would go (`TabLabel.paint`); beside an editor it goes to no place in the row.
    fn render_drop_label(&self, size: gpui::Size<Pixels>, cx: &App) -> AnyElement {
        /// `getDropTargetTopOffset`, `getDropTargetBottomOffset`.
        const TOP: Pixels = px(6.);
        const BOTTOM: Pixels = px(6. * 2. + 1.);
        let theme = cx.theme();
        let label = div().w(size.width).h(size.height);
        if self.groups.target.is_none_or(|target| target.zone.is_some()) {
            return label.into_any_element();
        }
        let area = div().size_full().bg(tab_drag::drop_area_background(theme));
        // `IslandsUICustomization.isRoundedTabDuringDrag`.
        let area = if theme.is_islands() {
            area.mt(TOP).h(size.height - BOTTOM).rounded(jolt_ui::current_theme::main_toolbar::button_radius(theme))
        } else {
            area
        };
        label.child(area).into_any_element()
    }

    /// The button with recent files and the tabs' actions (`JBTabsImpl.entryPointToolbar`).
    fn entry_point(&self, side: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let show = cx.listener(move |this, bounds: &Bounds<Pixels>, window, cx| this.show_entry_point(side, *bounds, window, cx));
        ActionButton::new("editor-tabs-entry-point", general::MORE_VERTICAL).action(ENTRY_POINT, None).on_click_bounds(show)
    }

    /// The popup of the button at `button` (`ActionButton.showActionGroupPopup`).
    fn show_entry_point(&mut self, side: usize, button: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(context) = self.selected(side).and_then(|index| self.tab_context(index, cx)) else { return };
        let floats = self.floating_side(window).is_some();
        let entries = present(crate::context_menus::entry_point_menu(ENTRY_POINT, &context, cx), &|item| {
            // Those of the main window don't work in a detached one yet.
            item.unported |= floats && matches!(item.id.as_ref(), "RecentFiles" | "RecentLocations" | "GotoFile");
            true
        });
        let entries = jolt_ui::list_popup::from_menu(entries);
        let popup = cx.new(|cx| ListPopup::new(None, entries, cx));
        let position = gpui::point(button.left() + px(2.), button.bottom());
        let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(index) = this.selected(side) {
                if !floats {
                    this.choose_side(index, side);
                }
                window.dispatch_action(Box::new(jolt_ui::PerformAction { id }), cx);
            }
        };
        ContextMenu::show_popup(self, |this| &mut this.context_menu, popup, position, None, choose, window, cx);
    }

    /// The button that lists the tabs out of view (`JBTabsImpl.moreToolbar`, `TabListAction`).
    fn list_button(&self, side: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        ActionButton::new("editor-tabs-list", general::CHEVRON_DOWN_LARGE)
            .action("TabList", None)
            .on_click(cx.listener(move |area, _, window, cx| area.show_hidden_tabs(side, None, window, cx)))
    }

    /// `canShowMorePopup`: whether the tabs of a group don't fit.
    pub(super) fn hides_tabs(&self, side: usize, cx: &App) -> bool {
        !TabOptions::hides_tabs(cx) && self.groups.activity.get(&side).is_some_and(|activity| activity.overflows)
    }

    /// `JBTabsImpl.showListPopup`: the tabs out of view, those after the ones in view under a line; `at` selects a row.
    pub(super) fn show_hidden_tabs(&mut self, side: usize, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let labels = self.labels(side, window, cx);
        let (bounds, active) = self.groups.activity.get(&side).map(|activity| (activity.bounds, activity.active)).unwrap_or_default();
        let layout = self.tabs_layout(&labels, bounds.size, cx);
        let Some(row) = layout.more().filter(|_| !TabOptions::hides_tabs(cx)) else { return };
        let offset = self.scroll_tabs(side, &layout, &labels, active, cx);
        let places = layout.places(offset);
        let hidden: Vec<_> = (0..labels.len()).filter(|&label| layout.is_hidden(label, places[label].as_ref())).collect();
        if hidden.is_empty() {
            return;
        }
        let after = hidden.iter().position(|&label| places[label].as_ref().is_none_or(|place| place.along.start >= 0.));
        let mut entries = vec![];
        for (position, &label) in hidden.iter().enumerate() {
            if position > 0 && after == Some(position) {
                entries.push(ListEntry::Separator);
            }
            entries.extend(labels[label].tab.map(|tab| self.hidden_tab_row(tab, side, position, window, cx)));
        }
        // `HIDDEN_INFOS_SELECT_INDEX_KEY`.
        let initial_index = at.map(|at| at.min(hidden.len() - 1));
        let popup = cx.new(|cx| ListPopup::new(None, entries, cx).with_style(ListStyle { initial_index, ..Default::default() }));
        // `getMoreRect`: the popup's corner is the button's bottom left one.
        let insets = ButtonInsets::new(&TabOptions::get(cx), cx.theme());
        let origin = if layout.vertical() {
            point(bounds.right() - insets.right - BUTTON_WIDTH * 2., bounds.bottom() - insets.insets.bottom)
        } else {
            let buttons = if row == 0 { BUTTON_WIDTH * 2. } else { BUTTON_WIDTH };
            let row_height = editor_tabs::row_height(cx.theme());
            let bottom = if TabOptions::get(cx).after() {
                bounds.bottom() - row_height * row as f32
            } else {
                bounds.top() + row_height * (row + 1) as f32
            };
            point(bounds.right() - insets.insets.right - buttons, bottom)
        };
        let (owner, main) = (cx.weak_entity(), window.window_handle());
        let chosen = move |id: Option<SharedString>, cx: &mut App| {
            let Some(path) = id else { return };
            let _ = main.update(cx, |_, window, cx| {
                owner.update(cx, |area, cx| {
                    if let Some(index) = area.tab_at(side, &path) {
                        let place = area.place(cx);
                        area.choose_side(index, side);
                        area.activate(index, window, cx);
                        area.left_tab(place);
                    }
                })
            });
        };
        let popup = PopupWindow::open_popup(popup, window.bounds().origin + origin, window, chosen, cx);
        self.groups.activity.entry(side).or_default().list = Some(popup);
    }

    /// The tab of the file at `path` in a group.
    fn tab_at(&self, side: usize, path: &str) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.in_side(side) && tab.path.to_string_lossy() == path)
    }

    /// A row of the hidden tabs' popup (`showListPopup`'s renderer): the tab's icon, name and close button.
    fn hidden_tab_row(&self, index: usize, side: usize, position: usize, window: &Window, cx: &Context<Self>) -> ListEntry {
        /// The panel's `Borders.empty(0, 5)`, its selection's the same, and its content's insets (0, 9, 0, 3).
        const PANEL_INSET: Pixels = px(5.);
        const CONTENT_LEFT: Pixels = px(9.);
        const CONTENT_RIGHT: Pixels = px(3.);
        /// `ActionsList.elementIconGap() - 2`.
        const GAP: Pixels = px(4.);
        /// Between the name and the button.
        const BUTTON_GAP: Pixels = px(30.);
        const HEIGHT: Pixels = px(26.);
        let (theme, options) = (cx.theme(), TabOptions::get(cx));
        let tab = &self.tabs[index];
        let name = self.tab_title(index, cx);
        let icon_size = px(16.);
        let mut font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        if tab.preview {
            font.style = gpui::FontStyle::Italic;
        }
        let text_width = px(jolt_ui::text_metrics::java_text_width(&name, &font, theme.ui_font_size, window).ceil());
        // `closeTabButtonOnTheRight`, which stays set without buttons.
        let at_left = options.close == 1;
        let button = if options.close != 2 || tab.pinned || tab.is_marked(&options) { icon_size } else { px(0.) };
        let start = PANEL_INSET + CONTENT_LEFT;
        let icon_x = start + if at_left { button + GAP } else { px(0.) };
        let text_x = icon_x + if options.icons { icon_size } else { px(0.) } + GAP;
        let text_end = text_x + text_width;
        let content_end = if at_left { text_end } else { text_end + BUTTON_GAP + button };
        let width = content_end + CONTENT_RIGHT + PANEL_INSET;
        let is_selected = self.selected(side) == Some(index);
        let color = status_color(tab, cx).unwrap_or_else(|| theme.color_or("Label.foreground", 0xD1D3D9));
        let (file, opacity) = (tab.icon, if is_selected { 1. } else { editor_tabs::unselected_alpha(theme) });
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        // `BoxLayout`: the middles of the icons and the name (`SimpleColoredComponent` without borders) are on a line that parts the
        // row as it parts the highest of them, whose middle is rounded.
        let (icon_middle, name_middle) = (f32::from(icon_size) as i32 / 2, metrics.height / 2);
        let (above, below) = (icon_middle.max(name_middle), icon_middle.max(metrics.height - name_middle));
        let middle = f32::from(HEIGHT) as i32 * above / (above + below);
        let (icon_top, component_top) = (px((middle - icon_middle) as f32), middle - name_middle);
        let text_top = metrics.top_for_baseline(component_top + metrics.colored_component_baseline(metrics.height));
        let line_height = metrics.line_height();
        let button = TabButton::of(tab, &options);
        let path = SharedString::from(tab.path.to_string_lossy().into_owned());
        let (owner, main, id) = (cx.weak_entity(), window.window_handle(), path.clone());
        let (text, size) = (name.clone(), theme.ui_font_size);
        let render = move |_: bool, _: &mut Window, cx: &mut App| {
            let group = SharedString::from(format!("hidden-tab-button-{position}"));
            let (owner, id) = (owner.clone(), id.clone());
            let press = move |event: &ClickEvent, _: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                let (owner, id, others) = (owner.clone(), id.clone(), event.modifiers().alt);
                // Not from within the popup, which closes.
                cx.defer(move |cx| {
                    let _ = main.update(cx, |_, window, cx| {
                        owner.update(cx, |area, cx| area.press_hidden_tab_button(side, &id, position, others, window, cx))
                    });
                });
            };
            let button = button.map(|button| {
                let place = div().id(("hidden-tab-button", position)).group(group.clone()).absolute().top(icon_top);
                let place = if at_left { place.left(start) } else { place.right(PANEL_INSET + CONTENT_RIGHT) };
                place.child(button.render(group, cx)).on_click(press)
            });
            let icon = options.icons.then(|| div().absolute().left(icon_x).top(icon_top).opacity(opacity).child(icon(file)));
            let name = div().absolute().left(text_x).top(text_top).font(font.clone()).text_size(size).line_height(line_height);
            let name = name.whitespace_nowrap().text_color(color);
            div().relative().size_full().children(icon).child(name.child(text.clone())).children(button).into_any_element()
        };
        let background = self.is_non_project(tab).then(|| crate::project_view::non_project_color(cx));
        ListEntry::Item(ListItem {
            custom: Some(CustomRow {
                height: HEIGHT.into(),
                width: width.into(),
                selection: None,
                inset: Some(PANEL_INSET.into()),
                background,
                render: std::rc::Rc::new(render),
            }),
            ..ListItem::new(path, name)
        })
    }

    /// A press of a row's button (`performTabActionInHiddenTabsList`): closes or unpins the tab, and lists the others again.
    fn press_hidden_tab_button(
        &mut self,
        side: usize,
        path: &str,
        position: usize,
        others: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(popup) = self.groups.activity.get_mut(&side).and_then(|activity| activity.list.take()) {
            popup.close(cx);
        }
        let Some(index) = self.tab_at(side, path) else { return };
        self.press_tab_button(index, side, others, window, cx);
        self.show_hidden_tabs(side, Some(position), window, cx);
    }

    /// `CloseTab.actionPerformed`: a pinned tab is unpinned; another one closes, or with ⌥ all but it.
    pub(super) fn press_tab_button(&mut self, index: usize, side: usize, others: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_side(index, side);
        let Some(tab) = self.tabs.get(index) else { return };
        if tab.pinned {
            self.tab_action("PinActiveEditorTab", index, window, cx);
        } else if TabOptions::get(cx).close == 2 {
            // `isCloseActionRestricted`: the dot of a changed file isn't a button when tabs have none.
        } else if others {
            self.close_unpinned(side, |other, _| other != index, window, cx);
        } else {
            self.close_label(index, window, cx);
        }
    }

    /// The divider between the tabs at a side and the editor, in a group `room` wide (`TabSideSplitter`).
    pub(super) fn tabs_divider(&self, side: usize, window: &Window, cx: &Context<Self>) -> Option<jolt_ui::splitter::DividerZone> {
        let options = TabOptions::get(cx);
        let room = self.groups.panes.get(&side)?.get().size.width;
        if !options.vertical() || room <= px(0.) {
            return None;
        }
        let width = self.column_width(side, &self.labels(side, window, cx));
        let at_right = options.after();
        // `JBTabsImpl.doLayout`: where the labels' rectangle ends, a pixel before the left ones do.
        let x = if at_right { room - width } else { width - editor_tabs::TOP_BORDER };
        let minimum = editor_tabs::SIDE_TABS_MINIMUM.min(f32::from(room) / 2.);
        let owner = cx.weak_entity();
        Some(jolt_ui::splitter::DividerZone::beside(("tabs-divider", side), x, minimum, move |proportion, by, cx| {
            let first = (proportion * f32::from(room)).floor().max(editor_tabs::SIDE_TABS_MINIMUM);
            let limit = if at_right { f32::from(room) - first } else { first };
            let _ = owner.update(cx, |area, cx| {
                area.groups.tab_limits.insert(side, limit);
                if by != jolt_ui::splitter::DividerMove::Dragged {
                    area.persist(cx);
                }
                cx.notify();
            });
        }))
    }
}
