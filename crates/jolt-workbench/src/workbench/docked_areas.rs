// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowPane.kt
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowPaneState.kt
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowHeader.kt (paintComponent)
// - platform/platform-impl/src/com/intellij/toolWindow/toolwindow.kt (isUltrawideLayout)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolWindowManagerImpl.kt (activateToolWindow, getAdjustedRatio)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolWindowManagerDecorators.kt (movedOrResized)
// - platform/platform-api/src/com/intellij/openapi/ui/ThreeComponentsSplitter.kt (doLayout)
// - platform/platform-api/src/com/intellij/openapi/ui/OnePixelDivider.java
// - platform/ide-core/src/com/intellij/openapi/wm/ToolWindowAnchor.java (isSplitVertically)

//! The areas of the frame that tool windows dock in, at the left, the right and the bottom of the
//! editors: how large each is, and how the two tool windows that share one split it.

use std::ops::Range;

use jolt_settings::AppearanceOptions;
use jolt_ui::advanced_settings::ALWAYS_SHOW_HEADER_ICONS;
use jolt_ui::splitter::{DividerDrag, DividerMove, DividerZone, MOUSE_ZONE, around_line, drag_proportion, layout_with_divider};

use super::*;
use crate::tool_window::DEFAULT_WEIGHT;

/// `ide.mainSplitter.min.size`: the least size of the editor area and of each docked area.
const SPLITTER_MIN_SIZE: Pixels = px(30.);
/// `InternalDecoratorImpl.showsHeaderIconsAlways`: a header narrower than this always shows its icons, and any if that is on.
const NARROW_HEADER: Pixels = px(120.);

/// How the docked areas are arranged (Settings | Appearance | Tool Windows).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Arrangement {
    /// The two tool windows at the left or the right are beside each other (`leftHorizontalSplit`, `rightHorizontalSplit`).
    left_side_by_side: bool,
    right_side_by_side: bool,
    /// The left and right areas take the frame's whole height, those at the bottom the editors' width (`wideScreenSupport`).
    widescreen: bool,
    /// Each tool window keeps a size of its own, rather than all of an area sharing one (`rememberSizeForEachToolWindowNewUI`).
    remembers_sizes: bool,
}

impl Arrangement {
    fn of(options: &AppearanceOptions) -> Self {
        Self {
            left_side_by_side: options.left_layout,
            right_side_by_side: options.right_layout,
            widescreen: options.widescreen_layout,
            remembers_sizes: options.remember_sizes,
        }
    }

    pub fn get(cx: &App) -> Self {
        Self::of(&frame_options::options(cx))
    }

    pub fn is_widescreen(self) -> bool {
        self.widescreen
    }

    /// `isSplitVertically`: two tool windows at `anchor` are above each other. At the bottom they are always beside each
    /// other.
    pub fn is_stacked(self, anchor: Anchor) -> bool {
        match anchor {
            Anchor::Left => !self.left_side_by_side,
            Anchor::Right => !self.right_side_by_side,
            Anchor::Bottom => false,
        }
    }

    /// `isUltrawideLayout`: two tool windows at the side `anchor` are beside each other, each with a width of its own.
    pub fn is_side_by_side(self, anchor: Anchor) -> bool {
        anchor != Anchor::Bottom && !self.is_stacked(anchor)
    }
}

/// The sizes of the docked areas, by `Anchor` (`ToolWindowPane` with its `ToolWindowPaneState`).
pub(super) struct DockedAreas {
    /// The sizes asked for (`ThreeComponentsSplitter.firstSize`, `lastSize`).
    sizes: [Pixels; 3],
    /// The part of the frame each area takes, for all its tool windows (`UnifiedToolWindowWeights`).
    pub weights: [f32; 3],
    /// How much of an area two tool windows share its first has (`Splitter.proportion`).
    proportions: [f32; 3],
    /// The proportions from before a second tool window hid, by the first (`idToSplitProportion`).
    kept_proportions: HashMap<&'static str, f32>,
    /// The arrangement the sizes were made for.
    arrangement: Arrangement,
    /// The UI's scale the sizes were made for.
    scale: f32,
}

impl Default for DockedAreas {
    fn default() -> Self {
        Self {
            sizes: [px(0.); 3],
            weights: [DEFAULT_WEIGHT; 3],
            proportions: [0.5; 3],
            kept_proportions: HashMap::new(),
            arrangement: Arrangement::default(),
            scale: factor(),
        }
    }
}

/// `normalizeWeight`.
fn normalize(weight: f32) -> f32 {
    if weight <= 0. {
        DEFAULT_WEIGHT
    } else if weight >= 1. {
        1. - DEFAULT_WEIGHT
    } else {
        weight
    }
}

/// `getAdjustedRatio`: the part `part` is of `total`, half a pixel more or less so that it gives the same size back.
fn adjusted_ratio(part: Pixels, total: Pixels, direction: f32) -> f32 {
    let (part, total) = (f32::from(part), f32::from(total));
    let ratio = part / total;
    ratio + ((part + direction) / total - ratio) / 2.
}

/// The frame's size in the direction in which an area at `anchor` has its size.
fn frame_size(anchor: Anchor, frame: gpui::Size<Pixels>) -> Pixels {
    if anchor == Anchor::Bottom { frame.height } else { frame.width }
}

fn find<'a>(tools: &'a mut [ToolWindowInfo], id: &str) -> &'a mut ToolWindowInfo {
    tools.iter_mut().find(|tool| tool.id == id).expect("a tool window of the frame")
}

impl DockedAreas {
    /// `setWeight`: the area at `anchor` takes the part `weight` of the frame.
    pub fn set_weight(&mut self, anchor: Anchor, weight: f32, frame: gpui::Size<Pixels>) {
        // In doubles, as `Dimension.getWidth` is: two weights together may come to a hair less than whole pixels.
        self.set_size(anchor, px((f64::from(f32::from(frame_size(anchor, frame))) * f64::from(weight)).trunc() as f32));
    }

    /// `ThreeComponentsSplitter.firstSize`, `lastSize`.
    fn set_size(&mut self, anchor: Anchor, size: Pixels) {
        self.sizes[anchor as usize] = size.max(SPLITTER_MIN_SIZE);
    }

    pub fn size(&self, anchor: Anchor) -> Pixels {
        self.sizes[anchor as usize]
    }

    /// `ToolWindowManagerImpl.activateToolWindow` for the hidden tool window `id`: it takes the size its area has for all
    /// of them, unless each keeps its own or it goes beside `beside`.
    pub fn share_size(&self, id: &str, beside: Option<&str>, tools: &mut [ToolWindowInfo], how: Arrangement) {
        let tool = find(tools, id);
        if !how.remembers_sizes && !(how.is_side_by_side(tool.anchor) && beside.is_some()) {
            tool.weight = self.weights[tool.anchor as usize];
        }
    }

    /// `addDecorator`: the docked tool window `id` shows, alone or next to `beside`.
    pub fn add(&mut self, id: &str, beside: Option<&str>, tools: &mut [ToolWindowInfo], frame: gpui::Size<Pixels>, how: Arrangement) {
        let tool = find(tools, id).clone();
        let anchor = tool.anchor;
        let Some(beside) = beside else { return self.set_weight(anchor, normalize(tool.weight), frame) };
        let other = find(tools, beside);
        let (proportion, weight) = if how.is_side_by_side(anchor) {
            // `getSideBySideSplitProportion`, `getSideBySideSplitWeight`: the area grows by the new one's width.
            let total = other.weight + tool.weight;
            let first = if tool.split { other.weight } else { tool.weight };
            let proportion = if total <= 0. { DEFAULT_WEIGHT } else { (first / total).clamp(0., 1.) };
            self.weights[anchor as usize] = normalize(total);
            (proportion, normalize(total))
        } else if tool.split {
            let kept = self.kept_proportions.get(other.id).copied();
            (kept.unwrap_or_else(|| normalize(other.side_weight / (other.side_weight + tool.side_weight))), normalize(other.weight))
        } else {
            (normalize(tool.side_weight), normalize(tool.weight))
        };
        self.proportions[anchor as usize] = proportion;
        self.set_weight(anchor, weight, frame);
    }

    /// `removeDecorator`: the docked tool window `id` hides, and the one next to it keeps its size.
    pub fn remove(&mut self, id: &str, beside: Option<&str>, tools: &mut [ToolWindowInfo], frame: gpui::Size<Pixels>) {
        let Some(beside) = beside else { return };
        // `getComponentWeight`: the weight follows the size (`resized`).
        let (beside, weight) = (find(tools, beside).id, find(tools, beside).weight);
        let tool = find(tools, id);
        let area = tool.anchor as usize;
        if tool.split {
            self.kept_proportions.insert(beside, self.proportions[area]);
        }
        self.weights[area] = weight;
        self.set_weight(tool.anchor, weight, frame);
    }

    /// `ToolWindowManagerDecorators.movedOrResized`: the tool windows `shown` at `anchor` keep the sizes they have as parts
    /// of the frame. The area is `area` large, and two share its `length`.
    fn resized(
        &mut self,
        anchor: Anchor,
        shown: &[&'static str],
        (area, length): (Pixels, Pixels),
        divider: f32,
        tools: &mut [ToolWindowInfo],
        frame: gpui::Size<Pixels>,
        how: Arrangement,
    ) {
        let total = frame_size(anchor, frame);
        let weight = adjusted_ratio(area, total, 1.);
        self.weights[anchor as usize] = weight;
        let [first, second] = shown else {
            for id in shown {
                find(tools, id).weight = weight;
            }
            return;
        };
        let first_length = self.first_length(anchor, length, divider);
        let second_length = (length - first_length - px(divider)).max(px(0.));
        for (id, own, sharing, direction) in
            [(first, first_length, first_length, 1.), (second, second_length, second_length + px(divider), -1.)]
        {
            let tool = find(tools, id);
            tool.side_weight = adjusted_ratio(sharing, length, direction).clamp(0., 1.);
            tool.weight = if how.is_side_by_side(anchor) { adjusted_ratio(own, total, 1.) } else { weight };
        }
    }

    /// `Splitter.doLayout`: what the first of two tool windows takes of the `length` they share.
    fn first_length(&self, anchor: Anchor, length: Pixels, divider: f32) -> Pixels {
        px(layout_with_divider(f32::from(length), self.proportions[anchor as usize], 0., 0., divider).0)
    }

    /// `ToolWindowPane.updateLayout`: another arrangement was chosen in the settings; an area whose two tool windows go
    /// beside each other takes the width of both, and that of the first when they go above each other. `shown` has the
    /// tool windows of each area.
    fn rearrange(&mut self, how: Arrangement, shown: [Vec<&'static str>; 3], tools: &mut [ToolWindowInfo], frame: gpui::Size<Pixels>) {
        let was = std::mem::replace(&mut self.arrangement, how);
        for anchor in [Anchor::Left, Anchor::Right] {
            let [first, second] = shown[anchor as usize][..] else { continue };
            if was.is_stacked(anchor) != how.is_stacked(anchor) {
                let (first, second) = (find(tools, first).weight, find(tools, second).weight);
                self.set_weight(anchor, if how.is_stacked(anchor) { first } else { first + second }, frame);
            }
        }
    }

    /// The areas take their parts of a frame that has another size than when their tool windows, `shown`, were added.
    fn resize_with(&mut self, frame: gpui::Size<Pixels>, shown: &[Vec<&'static str>; 3], tools: &mut [ToolWindowInfo], how: Arrangement) {
        for anchor in Anchor::ALL {
            let weight = match shown[anchor as usize][..] {
                [] => continue,
                [first, second] if how.is_side_by_side(anchor) => find(tools, first).weight + find(tools, second).weight,
                [first, ..] => find(tools, first).weight,
            };
            self.set_weight(anchor, normalize(weight), frame);
        }
    }

    /// The UI has the scale `scale` now: the areas keep their sizes on the screen, as `ThreeComponentsSplitter` does.
    pub fn rescale(&mut self, scale: f32) {
        let was = std::mem::replace(&mut self.scale, scale);
        if was != scale {
            self.sizes = self.sizes.map(|size| size * was / scale);
        }
    }

    /// `setSideWeight` for a tool window that shares its area.
    pub fn set_side_weight(&mut self, anchor: Anchor, split: bool, side_weight: f32) {
        self.proportions[anchor as usize] = normalize(if split { 1. - side_weight } else { side_weight });
    }
}

/// `ThreeComponentsSplitter.doLayout` for the outer panes `first` and `last` (0 when hidden) around
/// the inner one, in `total` length.
fn fit_splitter(first: Pixels, last: Pixels, total: Pixels) -> (Pixels, Pixels) {
    let lack = first + last - (total - SPLITTER_MIN_SIZE);
    if lack <= px(0.) {
        return (first, last);
    }
    let ratio = f32::from(first) / f32::from(first + last);
    let shrink = |size: Pixels, share: f32| {
        if size > px(0.) { (size - px((f32::from(lack) * share).trunc())).max(SPLITTER_MIN_SIZE) } else { size }
    };
    (shrink(first, ratio), shrink(last, 1. - ratio))
}

/// The divider being dragged, by what it resizes, or splits.
#[derive(Clone, Copy, Debug)]
pub(super) enum DraggedDivider {
    Area(Anchor),
    Split(Anchor),
    /// The edge of the tool window bar at a side.
    Bar(Anchor),
}

/// A divider's handle, which lies over what is at its sides: as far from it as `zone` says, across the line.
pub(super) fn handle(dragged: DraggedDivider, horizontal: bool, zone: Range<f32>, cx: &Context<Workbench>) -> DividerZone {
    let workbench = cx.weak_entity();
    DividerZone::new(SharedString::from(format!("divider-{dragged:?}")), horizontal, zone, move |drag, window, cx| {
        workbench.update(cx, |this, cx| this.drag_divider(dragged, drag, window, cx)).ok();
    })
}

/// The handle between a docked area and the editor: it lies over the gap between the two islands
/// (`ManyIslandDivider`), so it takes no space of its own.
pub(super) fn area_divider(anchor: Anchor, cx: &Context<Workbench>) -> impl IntoElement + use<> {
    let horizontal = anchor == Anchor::Bottom;
    // `Divider.isInside` takes both ends of its zone.
    let handle = handle(DraggedDivider::Area(anchor), horizontal, -MOUSE_ZONE / 2.0..MOUSE_ZONE / 2. + 1., cx);
    let line = div().flex_none().relative().child(handle);
    if horizontal { line.h(px(0.)).w_full() } else { line.w(px(0.)).h_full() }
}

/// The width of the divider between two tool windows: none between two islands (`ManyIslandDivider`), else a line.
fn split_divider_width(theme: &Theme) -> f32 {
    if theme.is_islands() { 0. } else { 1. }
}

/// `JBUI.CurrentTheme.ToolWindow.mainBorderColor`.
fn split_line_color(theme: &Theme) -> gpui::Hsla {
    theme.color_chain(&["ToolWindow.borderColor", "Borders.color"], 0x26282C)
}

impl Workbench {
    /// The docked tool windows that show, by area, the first of two that share one first.
    fn shown_by_area(&self) -> [Vec<&'static str>; 3] {
        Anchor::ALL.map(|anchor| self.visible(anchor).iter().map(|tool| tool.id).collect())
    }

    /// `getDockedInfoAt`: the docked tool window that shows in the other half of `tool`'s area.
    pub(super) fn docked_beside(&self, tool: &ToolWindowInfo) -> Option<&'static str> {
        self.visible(tool.anchor).iter().find(|other| other.split != tool.split).map(|other| other.id)
    }

    /// `ToolWindowManagerImpl.doShowWindow` for a docked tool window: the one in its place hides, and it shows.
    pub(super) fn show_docked(&mut self, id: &'static str, window: &Window, cx: &App) {
        let Some(tool) = self.tool_windows.iter().find(|tool| tool.id == id).cloned() else { return };
        let replaced = self.visible(tool.anchor).iter().find(|other| other.split == tool.split && other.id != id).map(|other| other.id);
        if let Some(replaced) = replaced {
            self.remove_docked(replaced, window);
        }
        let beside = self.docked_beside(&tool);
        self.docked.add(id, beside, &mut self.tool_windows, window.viewport_size(), Arrangement::get(cx));
        find(&mut self.tool_windows, id).visible = true;
    }

    /// A docked tool window hides, leaving its area to the one it shares it with.
    pub(super) fn remove_docked(&mut self, id: &'static str, window: &Window) {
        let Some(tool) = self.tool_windows.iter().find(|tool| tool.id == id && tool.visible).cloned() else { return };
        if !tool.floating {
            let beside = self.docked_beside(&tool);
            self.docked.remove(id, beside, &mut self.tool_windows, window.viewport_size());
        }
        find(&mut self.tool_windows, id).visible = false;
    }

    /// Follows the settings and what was resized since the last frame.
    pub(super) fn update_docked_areas(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (shown, frame, how) = (self.shown_by_area(), window.viewport_size(), Arrangement::get(cx));
        self.docked.rescale(factor());
        self.docked.rearrange(how, shown.clone(), &mut self.tool_windows, frame);
        // `ToolWindowPane.setWeight` waits for the size of a window that is about to be maximized. Here for any size that the
        // system gives a window as it opens: GNOME maximizes large ones, and other desktops may put it beside the others.
        if let Some(size) = &mut self.opening_size {
            if *size != frame {
                *size = frame;
                self.docked.resize_with(frame, &shown, &mut self.tool_windows, how);
            }
            return;
        }
        let divider = split_divider_width(cx.theme());
        for anchor in Anchor::ALL {
            let shown = &shown[anchor as usize];
            if !shown.is_empty() {
                let sizes = (self.area_size(anchor, window, cx), self.split_length(anchor, window, cx));
                self.docked.resized(anchor, shown, sizes, divider, &mut self.tool_windows, frame, how);
            }
        }
    }

    /// The docked sizes as laid out (`ThreeComponentsSplitter.doLayout`): when the window is too small
    /// to leave the editor `ide.mainSplitter.min.size`, the side panes give up the lack in proportion
    /// to their sizes, down to that minimum each. The stored sizes stay, for when it grows again.
    pub(super) fn fitted_sizes(&self, window: &Window, cx: &App) -> (Pixels, Pixels, Pixels) {
        let (width, height) = self.splitter_sizes(window, cx);
        let [left, right, bottom] =
            Anchor::ALL.map(|anchor| if self.visible(anchor).is_empty() { px(0.) } else { self.docked.size(anchor) });
        let (left, right) = fit_splitter(left, right, width);
        let (_, bottom) = fit_splitter(px(0.), bottom, height);
        (left, right, bottom)
    }

    /// The size of the area at `anchor` as laid out.
    pub(super) fn area_size(&self, anchor: Anchor, window: &Window, cx: &App) -> Pixels {
        let (left, right, bottom) = self.fitted_sizes(window, cx);
        match anchor {
            Anchor::Left => left,
            Anchor::Right => right,
            Anchor::Bottom => bottom,
        }
    }

    /// The length of the area at `anchor`, next to the editors or along them.
    fn area_length(&self, anchor: Anchor, window: &Window, cx: &App) -> Pixels {
        let (width, height) = self.splitter_sizes(window, cx);
        let (left, right, bottom) = self.fitted_sizes(window, cx);
        match (anchor, Arrangement::get(cx).widescreen) {
            (Anchor::Bottom, false) => width,
            (Anchor::Bottom, true) => width - left - right,
            (_, false) => height - bottom,
            (_, true) => height,
        }
    }

    /// The length two tool windows at `anchor` share.
    fn split_length(&self, anchor: Anchor, window: &Window, cx: &App) -> Pixels {
        if Arrangement::get(cx).is_side_by_side(anchor) { self.area_size(anchor, window, cx) } else { self.area_length(anchor, window, cx) }
    }

    /// Whether the header of `tool` always shows its icons.
    pub(super) fn shows_header_icons(&self, tool: &ToolWindowInfo, window: &Window, cx: &App) -> bool {
        let across = match tool.anchor {
            Anchor::Bottom => self.area_length(tool.anchor, window, cx),
            _ => self.area_size(tool.anchor, window, cx),
        };
        let shared = !Arrangement::get(cx).is_stacked(tool.anchor) && self.visible(tool.anchor).len() == 2;
        let width = if shared {
            let divider = split_divider_width(cx.theme());
            let first = self.docked.first_length(tool.anchor, across, divider);
            if tool.split { across - first - px(divider) } else { first }
        } else {
            across
        };
        width < NARROW_HEADER || ALWAYS_SHOW_HEADER_ICONS.is_on()
    }

    /// `ToolWindowHeader.paintComponent` in the New UI: a line along the header's last row for a tool window at the bottom,
    /// one with several tabs, one whose content starts with a toolbar, or one scrolled away from its top.
    pub(super) fn has_header_line(&self, tool: &ToolWindowInfo, cx: &App) -> bool {
        tool.anchor == Anchor::Bottom
            || tool.top_toolbar
            || match tool.id {
                layout::PROJECT => self.project_view.read(cx).is_scrolled(cx),
                layout::STRUCTURE => self.structure_view.read(cx).is_scrolled(cx),
                layout::BOOKMARKS => self.bookmarks_view.read(cx).is_scrolled(cx),
                layout::FIND => self.usage_views.read(cx).has_header_line(cx),
                layout::CHANGES => self.changes_window.read(cx).starts_with_toolbar(cx),
                layout::REPOSITORIES => self.repository_browsers.read(cx).has_header_line(cx),
                // Several tabs, and the filters of the log or, at a side, the problems' toolbar above.
                layout::PROBLEMS | "Version Control" => true,
                _ => false,
            }
    }

    /// The tool windows docked at `anchor`, above or beside each other when one is split.
    pub(super) fn render_docked(&self, anchor: Anchor, corners: IslandCorners, window: &Window, cx: &Context<Self>) -> Option<Div> {
        let visible = self.visible(anchor);
        if visible.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let size = self.area_size(anchor, window, cx);
        let stacked = Arrangement::get(cx).is_stacked(anchor);
        let area = div().flex().flex_none();
        let area = if stacked { area.flex_col() } else { area };
        let area = if anchor == Anchor::Bottom { area.h(size).w_full() } else { area.w(size).h_full() };
        let part = |tool: &ToolWindowInfo| {
            let (record, id) = (self.island_bounds.clone(), tool.id);
            div().relative().flex().min_w_0().min_h_0().child(
                island(theme, tool_window::background(theme), corners, self.render_tool_window(tool, window, cx)).flex_1().min_w_0().child(
                    gpui::canvas(move |bounds, _, _| _ = record.borrow_mut().insert(id, bounds), |_, _, _, _| {})
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                ),
            )
        };
        let [first, second] = visible[..] else { return Some(area.child(part(visible[0]).size_full())) };
        let divider = split_divider_width(theme);
        let first_length = self.docked.first_length(anchor, self.split_length(anchor, window, cx), divider);
        let first = part(first).flex_none().overflow_hidden();
        let first = if stacked { first.w_full().h(first_length) } else { first.h_full().w(first_length) };
        let handle = handle(DraggedDivider::Split(anchor), stacked, around_line(0.), cx);
        // Clicks count only on the line itself, not in the zone around it (`MyMouseAdapter` has no `mouseClicked`); between
        // islands there is none.
        let line = div()
            .id(SharedString::from(format!("split-line-{anchor:?}")))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| this.split_divider_clicked(anchor, event, cx)))
            .flex_none()
            .relative()
            .bg(split_line_color(theme))
            .child(handle);
        let line = if stacked { line.w_full().h(px(divider)) } else { line.h_full().w(px(divider)) };
        // The divider's handle lies over the second one too.
        Some(area.child(first).child(gpui::deferred(line)).child(part(second).flex_1().overflow_hidden()))
    }

    /// `OnePixelDivider.processMouseEvent`: a double click halves the area, and one with ⌘ (Ctrl) at a side puts the two
    /// tool windows beside or above each other, which is a setting.
    fn split_divider_clicked(&mut self, anchor: Anchor, event: &ClickEvent, cx: &mut Context<Self>) {
        if event.click_count() == 2 {
            self.docked.proportions[anchor as usize] = 0.5;
            cx.notify();
        } else if event.click_count() == 1 && event.modifiers().secondary(cx) && anchor != Anchor::Bottom {
            let mut options = frame_options::options(cx);
            let side_by_side = if anchor == Anchor::Left { &mut options.left_layout } else { &mut options.right_layout };
            *side_by_side = !*side_by_side;
            cx.defer(move |cx| frame_options::set_options(options, cx));
        }
    }

    /// Resizes what the dragged divider bounds: a docked area ends at the mouse (`ThreeComponentsSplitter.Divider`), and
    /// so does the first of two tool windows (`OnePixelDivider`).
    fn drag_divider(&mut self, dragged: DraggedDivider, drag: &DividerDrag, window: &mut Window, cx: &mut Context<Self>) {
        if drag.by != DividerMove::Dragged {
            self.bar_drag_offset = None;
            return;
        }
        let border = jolt_ui::window_header::border_width(window, cx);
        let position = drag.at - gpui::point(border, border);
        let viewport = window.viewport_size().map(|side| side - border * 2.);
        let (left, right) = self.side_widths(cx);
        match dragged {
            DraggedDivider::Bar(side) => self.drag_bar(side, drag.at.x, window, cx),
            DraggedDivider::Area(anchor) => {
                let size = match anchor {
                    Anchor::Left => position.x - left,
                    Anchor::Right => viewport.width - right - position.x,
                    Anchor::Bottom => viewport.height - status_bar_height(cx) - position.y,
                };
                self.resize_docked(anchor, size, window, cx)
            }
            DraggedDivider::Split(anchor) => {
                let how = Arrangement::get(cx);
                let start = match anchor {
                    _ if how.is_stacked(anchor) => viewport.height - status_bar_height(cx) - self.splitter_sizes(window, cx).1,
                    Anchor::Left => left,
                    Anchor::Right => viewport.width - right - self.area_size(anchor, window, cx),
                    Anchor::Bottom if how.widescreen => left + self.area_size(Anchor::Left, window, cx),
                    Anchor::Bottom => left,
                };
                let at = if how.is_stacked(anchor) { position.y } else { position.x } - start;
                let length = self.split_length(anchor, window, cx);
                self.docked.proportions[anchor as usize] = drag_proportion(f32::from(at), f32::from(length), 0., 0.);
                cx.notify();
            }
        }
    }

    /// The room the docked areas share with the editors, across and down.
    pub(super) fn splitter_sizes(&self, window: &Window, cx: &App) -> (Pixels, Pixels) {
        let border = jolt_ui::window_header::border_width(window, cx);
        let viewport = window.viewport_size().map(|side| side - border * 2.);
        let (left, right) = self.side_widths(cx);
        let toolbar = view_modes::shown_header_height(window, cx) + self.top_nav_bar_height(cx);
        (viewport.width - left - right, viewport.height - toolbar - status_bar_height(cx))
    }

    /// `ToolWindowPane.stretch` and `Divider.clamp`: the size `anchor`'s area takes, leaving
    /// itself, the area across from it and the editors their least.
    pub(super) fn resize_docked(&mut self, anchor: Anchor, size: Pixels, window: &Window, cx: &mut Context<Self>) {
        let (width, height) = self.splitter_sizes(window, cx);
        let (left, right, _) = self.fitted_sizes(window, cx);
        let max = match anchor {
            Anchor::Left => width - right,
            Anchor::Right => width - left,
            Anchor::Bottom => height,
        } - SPLITTER_MIN_SIZE;
        self.set_docked_size(anchor, size.min(max), cx)
    }

    pub(super) fn set_docked_size(&mut self, anchor: Anchor, size: Pixels, cx: &mut Context<Self>) {
        self.docked.set_size(anchor, size);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: gpui::Size<Pixels> = gpui::Size { width: px(1200.), height: px(800.) };

    fn beside() -> Arrangement {
        Arrangement { left_side_by_side: true, ..Default::default() }
    }

    /// The areas with the Project tool window shown and resized to a width.
    fn project_shown(width: f32, how: Arrangement) -> (DockedAreas, Vec<ToolWindowInfo>) {
        let (mut areas, mut tools) = (DockedAreas::default(), layout::default_layout());
        areas.add(layout::PROJECT, None, &mut tools, FRAME, how);
        assert_eq!(areas.size(Anchor::Left), px(300.));
        areas.resized(Anchor::Left, &[layout::PROJECT], (px(width), px(700.)), 0., &mut tools, FRAME, how);
        (areas, tools)
    }

    #[test]
    fn side_panes_give_way_to_the_editor() {
        assert_eq!(fit_splitter(px(300.), px(0.), px(1000.)), (px(300.), px(0.)));
        // A pane gives up what the editor lacks (as in IntelliJ at 450), and keeps its own least size.
        assert_eq!(fit_splitter(px(424.), px(0.), px(374.)), (px(344.), px(0.)));
        assert_eq!(fit_splitter(px(424.), px(0.), px(20.)), (px(30.), px(0.)));
        // Two panes give it up in proportion to their sizes.
        assert_eq!(fit_splitter(px(300.), px(100.), px(330.)), (px(225.), px(75.)));
    }

    #[test]
    fn areas_keep_their_size_on_the_screen_as_the_ui_scales() {
        let (mut areas, _) = project_shown(420., Arrangement::default());
        areas.set_size(Anchor::Left, px(420.));
        areas.rescale(1.5);
        assert_eq!(areas.size(Anchor::Left), px(280.));
        areas.rescale(1.);
        assert_eq!(areas.size(Anchor::Left), px(420.));
    }

    #[test]
    fn areas_take_their_parts_of_the_size_a_window_gets_at_its_opening() {
        let how = Arrangement::default();
        let (mut areas, mut tools) = project_shown(240., how);
        let shown = [vec![layout::PROJECT], vec![], vec![]];
        let wider = gpui::size(FRAME.width * 1.5, FRAME.height);
        areas.resize_with(wider, &shown, &mut tools, how);
        assert_eq!(areas.size(Anchor::Left), px(360.));
        // The next time it opens as before, and gets the same size again.
        areas.resize_with(FRAME, &shown, &mut tools, how);
        assert_eq!(areas.size(Anchor::Left), px(240.));
        areas.resize_with(wider, &shown, &mut tools, how);
        assert_eq!(areas.size(Anchor::Left), px(360.));
        // Two that share the area, as when they were added.
        for how in [how, beside()] {
            let (mut areas, mut tools) = project_shown(240., how);
            areas.add(layout::STRUCTURE, Some(layout::PROJECT), &mut tools, FRAME, how);
            let size = areas.size(Anchor::Left);
            areas.resize_with(FRAME, &[vec![layout::PROJECT, layout::STRUCTURE], vec![], vec![]], &mut tools, how);
            assert_eq!(areas.size(Anchor::Left), size);
        }
    }

    #[test]
    fn a_tool_window_takes_the_size_of_its_area() {
        let how = Arrangement::default();
        let (areas, mut tools) = project_shown(240., how);
        areas.share_size("Commit", None, &mut tools, how);
        assert_eq!(find(&mut tools, "Commit").weight, areas.weights[Anchor::Left as usize]);
        // With "Remember size for each tool window" it keeps its own.
        let (areas, mut tools) = project_shown(240., how);
        areas.share_size("Commit", None, &mut tools, Arrangement { remembers_sizes: true, ..how });
        assert_eq!(find(&mut tools, "Commit").weight, 0.25);
    }

    #[test]
    fn a_second_tool_window_halves_the_area_below_the_first() {
        let how = Arrangement::default();
        let (mut areas, mut tools) = project_shown(240., how);
        areas.add(layout::STRUCTURE, Some(layout::PROJECT), &mut tools, FRAME, how);
        assert_eq!(areas.size(Anchor::Left), px(240.));
        assert_eq!(areas.first_length(Anchor::Left, px(700.), 0.), px(350.));
        // Its proportion is back when it shows again.
        areas.proportions[0] = 0.7;
        areas.remove(layout::STRUCTURE, Some(layout::PROJECT), &mut tools, FRAME);
        areas.add(layout::STRUCTURE, Some(layout::PROJECT), &mut tools, FRAME, how);
        assert_eq!(areas.first_length(Anchor::Left, px(700.), 0.), px(490.));
    }

    #[test]
    fn beside_each_other_both_keep_their_widths() {
        let how = beside();
        let (mut areas, mut tools) = project_shown(240., how);
        areas.add(layout::STRUCTURE, Some(layout::PROJECT), &mut tools, FRAME, how);
        // The Structure tool window's own 300.
        assert_eq!(areas.size(Anchor::Left), px(540.));
        assert_eq!(areas.first_length(Anchor::Left, px(540.), 0.), px(240.));
        let sizes = (px(540.), px(540.));
        areas.resized(Anchor::Left, &[layout::PROJECT, layout::STRUCTURE], sizes, 0., &mut tools, FRAME, how);
        areas.remove(layout::PROJECT, Some(layout::STRUCTURE), &mut tools, FRAME);
        assert_eq!(areas.size(Anchor::Left), px(300.));
    }

    #[test]
    fn choosing_side_by_side_widens_the_area() {
        let how = Arrangement::default();
        let (mut areas, mut tools) = project_shown(300., how);
        areas.add(layout::STRUCTURE, Some(layout::PROJECT), &mut tools, FRAME, how);
        let both = vec![layout::PROJECT, layout::STRUCTURE];
        areas.resized(Anchor::Left, &both, (px(300.), px(700.)), 0., &mut tools, FRAME, how);
        areas.rearrange(beside(), [both.clone(), vec![], vec![]], &mut tools, FRAME);
        // In single precision they would come to 601.
        assert_eq!(areas.size(Anchor::Left), px(600.));
        areas.resized(Anchor::Left, &both, (px(600.), px(600.)), 0., &mut tools, FRAME, beside());
        areas.rearrange(how, [both, vec![], vec![]], &mut tools, FRAME);
        assert_eq!(areas.size(Anchor::Left), px(300.));
    }
}
