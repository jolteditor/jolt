// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorGutterComponentImpl.java (processIconsRowForY,
//   getPointInfo, shouldBeShown, calcLineMarkerAreaWidth, invokeGutterAction, invokePopup, computeTooltipInBackground, showToolTip)
// - platform/platform-impl/src/com/intellij/ide/IdeTooltipManager.kt (eventDispatched)
// - platform/platform-impl/src/com/intellij/codeInsight/hint/LineTooltipRenderer.java
// - platform/platform-impl/src/com/intellij/codeInsight/hint/LocalHintManager.java
// - platform/bookmarks/src/com/intellij/ide/bookmark/GutterLineBookmarkRenderer.kt
// - platform/bookmarks/frontend/src/LineBookmarkListener.kt

//! The icons in the gutter: where they are, their tooltips and what clicks on them do.

use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, HitboxBehavior, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseExitEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement as _, Styled, Subscription,
    Window, div, point, px,
};
use jolt_ui::bookmark_icon::{BookmarkIcon, BookmarkIconSize};
use jolt_ui::editor_hint::{self, GutterTooltip};
use jolt_ui::ide_tooltip::IdeTooltips;

use super::{AREA_BAR_WIDTH, Editor, EditorEvent, line_row};
use crate::gutter::{GAP_BETWEEN_ICONS, GutterArea, GutterLayout, GutterScale};
use crate::markup::{AreaBar, GutterIcon, RangeHighlighter, TargetArea, lines_area};

/// `HighlighterLayer.ERROR + 1`, a bookmark's.
pub(super) const BOOKMARK_LAYER: i32 = 5001;
/// `buildGutterRenderersCache`: the most icons a row shows.
const MOST_ICONS: usize = 4;

/// A line's bookmark, as its owner tells it (`GutterLineBookmarkRenderer`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GutterBookmark {
    pub line: usize,
    pub sign: Option<char>,
    pub tooltip: SharedString,
}

/// What a click on a bookmark's icon, or where one would be, asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BookmarkClick {
    /// `getClickAction`, or `LineBookmarkListener.mouseClicked` beside the icons.
    Toggle,
    /// `getMiddleButtonClickAction`: with the middle button, or the left one and Alt.
    Edit,
}

#[derive(Clone)]
enum Icon {
    Marker(GutterIcon),
    Bookmark(GutterBookmark),
}

/// The icons of the lines, found once for a text, its folds and what has icons.
#[derive(Default)]
pub(super) struct IconCache {
    shown: Option<ShownIcons>,
    /// The room that rows of them take, at the editor's scale and the screen's.
    widths: Option<((f32, f32), Rc<Vec<Vec<f32>>>)>,
}

struct ShownIcons {
    highlighters: Rc<Vec<RangeHighlighter>>,
    bookmarks: Rc<Vec<GutterBookmark>>,
    with_bookmarks: bool,
    icons: Rc<Vec<(usize, Icon)>>,
}

/// Icons with their numbers and lines, by the row that `row_of` gives a line, no more than a row shows.
fn icon_rows<'a>(
    icons: impl Iterator<Item = (usize, &'a (usize, Icon))>,
    row_of: impl Fn(usize) -> usize,
) -> Vec<(usize, Vec<(usize, usize, &'a Icon)>)> {
    let mut rows: Vec<(usize, Vec<(usize, usize, &Icon)>)> = Vec::new();
    for (index, (line, icon)) in icons {
        let row = row_of(*line);
        match rows.last_mut().filter(|(at, _)| *at == row) {
            Some((_, icons)) if icons.len() == MOST_ICONS => {}
            Some((_, icons)) => icons.push((index, *line, icon)),
            None => rows.push((row, vec![(index, *line, icon)])),
        }
    }
    rows
}

/// An icon in view.
struct PlacedIcon {
    /// Its number among all, in view or not.
    index: usize,
    icon: Icon,
    row: usize,
    line: usize,
    /// From the gutter's left, or, mirrored, its right, and from the editor's top.
    x: f32,
    y: Pixels,
    /// The image's side, and the room it takes.
    side: f32,
    width: f32,
}

/// The icon tooltips' state.
#[derive(Default)]
pub(super) struct IconTooltips {
    tooltips: IdeTooltips,
    /// The texts asked for last, by their keys.
    texts: Vec<(u64, GutterTooltip)>,
    asked: u64,
    /// What the last one asked for is shown over.
    over: Option<ShownOver>,
}

/// The view a tooltip was asked for in, whose changes hide it (`LineTooltipRenderer.show`: `HIDE_BY_SCROLLING`,
/// `HIDE_BY_TEXT_CHANGE`, `HIDE_BY_ANY_KEY`).
struct ShownOver {
    scroll: Point<Pixels>,
    text: ropey::Rope,
    _keys: Subscription,
}

impl Editor {
    /// The bookmarks of the file's lines, for the gutter and the error stripe.
    pub fn set_bookmarks(&mut self, bookmarks: Vec<GutterBookmark>, cx: &mut Context<Self>) {
        if *self.bookmarks == bookmarks {
            return;
        }
        self.bookmarks = Rc::new(bookmarks);
        self.update_stripe_marks(cx);
        cx.notify();
    }

    /// The line highlighters of the bookmarks, where the color scheme gives them a background.
    pub(super) fn bookmark_highlighters(&self, cx: &App) -> Vec<RangeHighlighter> {
        let attributes = self.scheme(cx).attributes_or_fallback("BOOKMARKS_ATTRIBUTES");
        let Some(background) = attributes.and_then(|attributes| attributes.background) else { return Vec::new() };
        let highlighter = |bookmark: &GutterBookmark| {
            let mut highlighter =
                RangeHighlighter::new(TargetArea::Lines { start_line: bookmark.line, end_line: bookmark.line + 1 }, BOOKMARK_LAYER);
            highlighter.background = Some(jolt_ui::hsla(background));
            highlighter
        };
        self.bookmarks.iter().map(highlighter).collect()
    }

    /// The icons of the lines, by line and then as they were added. Those whose lines are wholly folded don't show
    /// (`FoldingUtil.isHighlighterFolded`), nor do bookmarks with the gutter icons off (`shouldBeShown`).
    fn shown_icons(&self, cx: &App) -> Rc<Vec<(usize, Icon)>> {
        let shows_all = self.decorations(cx).gutter_icons;
        let mut cached = self.layout.icons.borrow_mut();
        let cached = cached.get_or_insert_default();
        let known = |shown: &&ShownIcons| {
            let of = (&shown.highlighters, &shown.bookmarks);
            Rc::ptr_eq(of.0, &self.highlighters) && Rc::ptr_eq(of.1, &self.bookmarks) && shown.with_bookmarks == shows_all
        };
        if let Some(shown) = cached.shown.as_ref().filter(known) {
            return shown.icons.clone();
        }
        let folds: Vec<_> = self.layout.folds.outermost().map(|region| region.range.clone()).collect();
        let folded = |area: Range<usize>| {
            let before = folds.partition_point(|fold| fold.start <= area.start);
            folds[..before].last().is_some_and(|fold| fold.contains(&area.start) && area.end <= fold.end)
        };
        let markers = self.highlighters.iter().filter_map(|highlighter| {
            let icon = highlighter.gutter_icon.clone().filter(|_| !folded(highlighter.affected_area(&self.document)))?;
            Some((highlighter.first_line(&self.document), Icon::Marker(icon)))
        });
        let shown = |bookmark: &&GutterBookmark| shows_all && !folded(lines_area(&self.document, bookmark.line, bookmark.line + 1));
        let bookmarks = self.bookmarks.iter().filter(shown).map(|bookmark| (bookmark.line, Icon::Bookmark(bookmark.clone())));
        // Whoever has them moves them only after an edit.
        let lines = self.document.line_count();
        let mut icons: Vec<_> = markers.chain(bookmarks).filter(|(line, _)| *line < lines).collect();
        icons.sort_by_key(|(line, _)| *line);
        let icons = Rc::new(icons);
        *cached = IconCache {
            shown: Some(ShownIcons {
                highlighters: self.highlighters.clone(),
                bookmarks: self.bookmarks.clone(),
                with_bookmarks: shows_all,
                icons: icons.clone(),
            }),
            widths: None,
        };
        icons
    }

    /// The room that the icons of each row take, for the width of their area, without rows like another. How long lines wrap
    /// depends on that, and doesn't bring icons together.
    pub(super) fn icon_widths(&self, cx: &App) -> Rc<Vec<Vec<f32>>> {
        if self.bookmarks.is_empty() && self.highlighters.is_empty() {
            return Rc::default();
        }
        let icons = self.shown_icons(cx);
        let scale = self.gutter_scale(cx);
        let scales = (scale.editor, scale.device);
        if let Some(cached) = &*self.layout.icons.borrow()
            && let Some((_, widths)) = cached.widths.as_ref().filter(|(at, _)| *at == scales)
        {
            return widths.clone();
        }
        let folds: Vec<_> = self.layout.folds.outermost().map(|region| region.range.clone()).collect();
        // The line whose row a line starts in, which folds may join it to.
        let first_line = |mut line| {
            loop {
                let start = self.document.char_index(line, 0);
                let before = folds.partition_point(|fold| fold.start < start);
                let Some(fold) = folds[..before].last().filter(|fold| start <= fold.end) else { return line };
                line = self.document.position_of(fold.start).0;
            }
        };
        let mut widths: Vec<Vec<f32>> = Vec::new();
        for (_, icons) in icon_rows(icons.iter().enumerate(), first_line) {
            let row = icons.iter().map(|(_, _, icon)| icon.measures(scale).1).collect();
            if !widths.contains(&row) {
                widths.push(row);
            }
        }
        let widths = Rc::new(widths);
        self.layout.icons.borrow_mut().get_or_insert_default().widths = Some((scales, widths.clone()));
        widths
    }

    /// `processIconsRowForY`, for the rows in view: icons from the area's left plus 2, each a gap after the last, and
    /// bookmarks (`Alignment.RIGHT`) from its right in the same way, at the height of the line's text
    /// (`getTextAlignmentShift`).
    fn placed_icons(&self, gutter: &GutterLayout, cx: &App) -> Vec<PlacedIcon> {
        if self.embedded.is_some() || gutter.width == 0. {
            return Vec::new();
        }
        let metrics = self.metrics(cx);
        let line_height = metrics.line_height;
        let scale = self.gutter_scale(cx);
        let view = self.painted_bounds().size.height;
        let mut placed = Vec::new();
        if self.bookmarks.is_empty() && self.highlighters.is_empty() {
            return placed;
        }
        let projection = self.projection(cx);
        let icons = self.shown_icons(cx);
        let near = if view > px(0.) { self.lines_near_view(view, cx) } else { 0..usize::MAX };
        let first = icons.partition_point(|(line, _)| *line < near.start);
        let in_view = icons.iter().enumerate().skip(first).take_while(|(_, (line, _))| *line < near.end);
        for (row, icons) in icon_rows(in_view, |line| line_row(&self.document, projection.as_deref(), line, true)) {
            let top = metrics.line_height_px() * row as f32 - self.scroll.y;
            if top + px(line_height as f32) < px(0.) || (view > px(0.) && top > view) {
                continue;
            }
            let (mut left, mut right) = (gutter.icons_x + 2., gutter.icons_x + gutter.icons_width);
            for (index, line, icon) in icons {
                let (side, width) = icon.measures(scale);
                let x = match &icon {
                    Icon::Marker(_) => {
                        left += width + GAP_BETWEEN_ICONS;
                        left - width - GAP_BETWEEN_ICONS
                    }
                    Icon::Bookmark(_) => {
                        right -= width + GAP_BETWEEN_ICONS;
                        right + GAP_BETWEEN_ICONS
                    }
                };
                let size = width as i32;
                let shift = ((line_height - size) / 2).max(metrics.ascent - size);
                placed.push(PlacedIcon { index, icon: icon.clone(), row, line, x, y: top + px(shift as f32), side, width });
            }
        }
        placed
    }

    /// The icons in view. A marker's click performs its action (`isNavigateAction`, which also gives the hand cursor).
    pub(super) fn gutter_icons(&self, gutter: &GutterLayout, cx: &App) -> Vec<AnyElement> {
        let element = |placed: PlacedIcon| {
            let PlacedIcon { index, icon, x, y, side, .. } = placed;
            let base = div()
                .id(("gutter-icon", index))
                .absolute()
                .top(y)
                .when(self.mirrored, |d| d.right(px(x)))
                .when(!self.mirrored, |d| d.left(px(x)))
                .size(px(side));
            match icon {
                Icon::Marker(icon) => {
                    let (focus, control_focus) = (self.focus_handle.clone(), self.focus_handle.clone());
                    let on_click = icon.on_click.clone();
                    let on_control_click = icon.on_click.clone();
                    base.cursor_pointer()
                        // `MyMouseAdapter.mousePressed`: any press in the editor gives it the focus.
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            window.focus(&focus, cx);
                            cx.stop_propagation();
                        })
                        // It has no menu (`getPopupMenuActions`). A click with Control comes as one of the right button on macOS.
                        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
                            window.focus(&control_focus, cx);
                            cx.stop_propagation();
                        })
                        .on_mouse_up(MouseButton::Right, move |_, window, cx| {
                            if cfg!(target_os = "macos") && jolt_ui::popup_window::held_modifiers(window, cx).control {
                                on_control_click(window, cx);
                            }
                        })
                        .on_click(move |event, window, cx| {
                            if event.standard_click() {
                                on_click(window, cx);
                            }
                        })
                        .child(jolt_ui::icon(icon.path.clone()).size(px(side)))
                        .when(icon.unported, jolt_ui::unported::Unported::unported)
                        .into_any_element()
                }
                Icon::Bookmark(bookmark) => {
                    base.child(BookmarkIcon::new(bookmark.sign, BookmarkIconSize::Gutter).scaled(side)).into_any_element()
                }
            }
        };
        self.placed_icons(gutter, cx).into_iter().map(element).collect()
    }

    /// The bars in view whose lines aren't folded, from the editor's top (`getLineRendererRectangle`).
    fn placed_bars(&self, gutter: &GutterLayout, cx: &App) -> Vec<(&AreaBar, Range<Pixels>)> {
        if self.embedded.is_some() || gutter.width == 0. {
            return Vec::new();
        }
        let line_height = self.metrics(cx).line_height_px();
        let view = self.painted_bounds().size.height;
        let projection = self.projection(cx);
        let y = |line, first| line_height * line_row(&self.document, projection.as_deref(), line, first) as f32 - self.scroll.y;
        let place = |highlighter: &'_ RangeHighlighter| match highlighter.target {
            TargetArea::Lines { start_line, end_line } if start_line < end_line => {
                Some(y(start_line, true)..y(end_line - 1, false) + line_height)
            }
            _ => None,
        };
        let bars = self.highlighters.iter().filter_map(|highlighter| Some((highlighter.area_bar.as_ref()?, place(highlighter)?)));
        bars.filter(|(_, lines)| lines.end > px(0.) && lines.start < view).collect()
    }

    /// The places of the bars, for the cursor and a click (`ActiveGutterRenderer.canDoAction`, `doAction`).
    pub(super) fn area_bars(&self, gutter: &GutterLayout, cx: &App) -> Vec<AnyElement> {
        let left = gutter.separator_x - AREA_BAR_WIDTH;
        let element = |(index, (bar, lines)): (usize, (&AreaBar, Range<Pixels>))| {
            let on_click = bar.on_click.clone();
            div()
                .id(("area-bar", index))
                .absolute()
                .top(lines.start)
                .h(lines.end - lines.start)
                .w(px(AREA_BAR_WIDTH))
                .when(self.mirrored, |d| d.right(px(left)))
                .when(!self.mirrored, |d| d.left(px(left)))
                .cursor_pointer()
                .on_click(move |event, window, cx| {
                    if event.standard_click() {
                        on_click(window, cx);
                    }
                })
                .into_any_element()
        };
        self.placed_bars(gutter, cx).into_iter().enumerate().map(element).collect()
    }

    fn bar_under(&self, at: Point<Pixels>, cx: &App) -> Option<&AreaBar> {
        self.gutter_area(at, cx)?;
        let (gutter, bounds) = (self.gutter(cx), self.painted_bounds());
        let x = if self.mirrored { bounds.right() - at.x } else { at.x - bounds.origin.x };
        let y = at.y - bounds.origin.y;
        if x < px(gutter.separator_x - AREA_BAR_WIDTH) || x >= px(gutter.separator_x) {
            return None;
        }
        self.placed_bars(&gutter, cx).into_iter().find(|(_, lines)| lines.contains(&y)).map(|(bar, _)| bar)
    }

    /// The line at a point among the icons of the gutter, if there is one.
    pub fn line_over_icons(&self, at: Point<Pixels>, cx: &App) -> Option<usize> {
        let (gutter, bounds) = (self.gutter(cx), self.painted_bounds());
        let x = f32::from(if self.mirrored { bounds.right() - at.x } else { at.x - bounds.origin.x });
        let is_over = gutter.width > 0. && (gutter.icons_x..=gutter.icons_x + gutter.icons_width).contains(&x);
        if is_over && bounds.contains(&at) { self.line_at(at.y, cx) } else { None }
    }

    /// `getPointInfo`: the icon at `at`, its middle in the window (in whole points), and whether its tooltip goes below it: the
    /// first of several in a row does.
    fn icon_under(&self, at: Point<Pixels>, cx: &App) -> Option<(PlacedIcon, Point<Pixels>, bool)> {
        self.gutter_area(at, cx)?;
        let gutter = self.gutter(cx);
        let bounds = self.painted_bounds();
        let placed = self.placed_icons(&gutter, cx);
        let on_component = |x: f32| if self.mirrored { bounds.right() - px(x) } else { bounds.origin.x + px(x) };
        let over = |icon: &PlacedIcon| {
            let (one, other) = (on_component(icon.x), on_component(icon.x + icon.width));
            let top = bounds.origin.y + icon.y;
            one.min(other) <= at.x && at.x <= one.max(other) && top <= at.y && at.y <= top + px(icon.width)
        };
        let found = placed.iter().position(over)?;
        let row = placed[found].row;
        let in_row = || placed.iter().filter(|icon| icon.row == row);
        let below = in_row().count() > 1 && in_row().all(|icon| icon.x >= placed[found].x);
        let icon = placed.into_iter().nth(found)?;
        let half = (icon.width as i32 / 2) as f32;
        let middle = point(on_component(icon.x + half), bounds.origin.y + icon.y + px(half));
        Some((icon, middle, below))
    }

    /// The line whose bookmark's icon is at `at`.
    pub(super) fn bookmark_under(&self, at: Point<Pixels>, cx: &App) -> Option<usize> {
        self.icon_under(at, cx).filter(|(placed, ..)| matches!(placed.icon, Icon::Bookmark(_))).map(|(placed, ..)| placed.line)
    }

    /// `invokeGutterAction`: a button that was pressed in the gutter is released over a bookmark's icon, or elsewhere among the
    /// icons, where a bookmark is put.
    pub(super) fn release_over_icon(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(press) = self.gutter_press else { return };
        let click = match event.button {
            MouseButton::Middle => BookmarkClick::Edit,
            MouseButton::Left if event.modifiers.alt => BookmarkClick::Edit,
            MouseButton::Left => BookmarkClick::Toggle,
            _ => return,
        };
        // `ToggleBookmarkAction.isUnexpected`: a plain click with the left button does nothing, one with Command (Control
        // elsewhere) does.
        if click == BookmarkClick::Toggle && !event.modifiers.secondary(cx) {
            return;
        }
        if let Some(line) = self.bookmark_under(event.position, cx) {
            cx.emit(EditorEvent::BookmarkClicked { line, click });
        } else if click == BookmarkClick::Toggle
            && press.area == GutterArea::LineMarkers
            && !press.dragged
            && self.gutter_area(event.position, cx) == Some(GutterArea::LineMarkers)
            && let Some(line) = self.line_at(event.position.y, cx)
        {
            cx.emit(EditorEvent::BookmarkClicked { line, click });
        }
    }

    /// `IdeTooltipManager.eventDispatched`, which hears of the mouse all over the frame: where the mouse isn't over the editor
    /// itself, a move may hide the tooltip. A press in the editor does (`LocalHintManager`'s `mousePressed`), also one that an
    /// icon takes.
    pub(super) fn watch_icon_tooltip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        gpui::canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, editor_area, window, _| {
                let (moved, exited, area) = (this.clone(), this.clone(), editor_area.clone());
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase.capture() && !area.is_hovered(window) {
                        moved.update(cx, |editor, cx| editor.move_off_icons(event.position, window, cx)).ok();
                    }
                });
                window.on_mouse_event(move |event: &MouseExitEvent, phase, window, cx| {
                    if phase.capture() {
                        exited.update(cx, |editor, cx| editor.move_off_icons(event.position, window, cx)).ok();
                    }
                });
                window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                    if phase.capture() && editor_area.is_hovered(window) {
                        this.update(cx, |editor, cx| editor.hide_icon_tooltip(window, cx)).ok();
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    /// The mouse left the gutter for a point, which may be on the tooltip (`IdeTooltipManager`'s `MOUSE_EXITED`).
    pub(super) fn move_off_icons(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.icon_tooltips.asked > 0 {
            self.icon_tooltips.tooltips.mouse_moved_away(at, |editor: &mut Self| &mut editor.icon_tooltips.tooltips, window, cx);
        }
    }

    /// `mouseMoved` in the gutter: the tooltip of the icon there is to show, and one that shows for another place to go.
    pub(super) fn move_over_icons(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        fn this(editor: &mut Editor) -> &mut IdeTooltips {
            &mut editor.icon_tooltips.tooltips
        }
        if self.gutter_area(at, cx).is_none() || self.icon_tooltips.tooltips.is_under(at) {
            return self.move_off_icons(at, window, cx);
        }
        if self.icon_tooltips.asked > 0 {
            self.icon_tooltips.tooltips.owner_mouse_moved(at, this, window, cx);
        }
        let tooltip = self.icon_under(at, cx).and_then(|(placed, middle, below)| match placed.icon {
            Icon::Marker(icon) => Some((icon.tooltip?, middle, below)),
            Icon::Bookmark(bookmark) => Some((bookmark.tooltip.into(), middle, below)),
        });
        // `mouseMoved`: beside the icons, that of the line's annotation, below the mouse.
        let tooltip = tooltip.or_else(|| {
            let (line, provider) = self.annotation_under(at, cx).zip(self.annotation_provider())?;
            Some((provider.tooltip(line, cx)?, at, true))
        });
        let tooltip = tooltip.or_else(|| Some((self.bar_under(at, cx)?.tooltip.clone(), at, true)));
        let Some((text, middle, below)) = tooltip.filter(|_| window.is_window_active()) else { return };
        let size = editor_hint::gutter_tooltip_size(&text, window, cx);
        let icons = &mut self.icon_tooltips;
        // `showTooltipByMouseMove`: one with the same text (`LineTooltipRenderer.equals`) stays where it is.
        if icons.tooltips.current().is_some_and(|shown| icons.texts.iter().any(|(key, known)| *key == shown && known.text == text.text)) {
            return icons.tooltips.keep();
        }
        icons.asked += 1;
        let (key, shown) = (icons.asked, icons.tooltips.painted());
        icons.texts.retain(|(key, _)| Some(*key) == shown);
        icons.texts.push((key, text));
        let look = if below { editor_hint::gutter_tooltip_below } else { editor_hint::gutter_tooltip_at_right };
        icons.tooltips.show_with(key, middle, size, look, this, window, cx);
        let (owner, editor) = (window.window_handle(), cx.weak_entity());
        let keys = super::on_any_key(cx, move |window, cx| {
            if window.window_handle() == owner {
                editor.update(cx, |editor, cx| editor.hide_icon_tooltip(window, cx)).ok();
            }
        });
        icons.over = Some(ShownOver { scroll: self.scroll, text: self.document.rope().clone(), _keys: keys });
    }

    /// Whether a tooltip of the gutter covers a point.
    pub(super) fn is_under_icon_tooltip(&self, at: Point<Pixels>) -> bool {
        self.icon_tooltips.tooltips.is_under(at)
    }

    /// Hides it, or drops one that is still to show.
    pub(super) fn hide_icon_tooltip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.icon_tooltips.over = None;
        if self.icon_tooltips.asked > 0 {
            self.icon_tooltips.tooltips.hide_now(true, |editor: &mut Self| &mut editor.icon_tooltips.tooltips, window, cx);
        }
    }

    pub(super) fn render_icon_tooltip(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let is_over = |over: &ShownOver| over.scroll == self.scroll && over.text.is_instance(self.document.rope());
        if self.icon_tooltips.over.as_ref().is_some_and(|over| !is_over(over)) {
            self.hide_icon_tooltip(window, cx);
        }
        let key = self.icon_tooltips.tooltips.painted()?;
        let (_, text) = self.icon_tooltips.texts.iter().find(|(at, _)| *at == key)?;
        let this = cx.weak_entity();
        let open = move |link: &SharedString, window: &mut Window, cx: &mut App| {
            let provider = this.update(cx, |editor, cx| {
                editor.hide_icon_tooltip(window, cx);
                editor.annotation_provider()
            });
            if let Ok(Some(provider)) = provider {
                provider.open_link(link, window, cx);
            }
        };
        let (width, height) = editor_hint::gutter_tooltip_size(text, window, cx);
        // The balloon is before the editor: what is under it doesn't see the mouse.
        let content = div()
            .w(px(width))
            .h(px(height))
            .occlude()
            .cursor_default()
            .on_mouse_move(cx.listener(|editor, event: &MouseMoveEvent, window, cx| editor.move_over_icons(event.position, window, cx)))
            .child(editor_hint::gutter_tooltip_content(text, Rc::new(open), window, cx))
            .into_any_element();
        self.icon_tooltips.tooltips.render(content, window, cx)
    }
}

impl Icon {
    /// Its side as drawn, and the room it takes (`scaleIcon`, `getIconWidth`).
    fn measures(&self, scale: GutterScale) -> (f32, f32) {
        match self {
            Self::Marker(icon) => (scale.icon(icon.size), scale.icon_width(icon.size)),
            // The icons around a bookmark's hide that it can be scaled.
            Self::Bookmark(_) => {
                let side = BookmarkIconSize::Gutter.side();
                (scale.stretched(side), scale.width(side))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_bookmark_may_be_past_the_end_after_an_edit(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let document = std::sync::Arc::new(crate::Document::from_text("a\nb\nc\nd"));
        let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
        window
            .update(cx, |editor, window, cx| {
                editor.set_bookmarks(vec![GutterBookmark { line: 3, sign: None, tooltip: "d".into() }], cx);
                assert_eq!(editor.shown_icons(cx).len(), 1);
                editor.select_range(0, 7, cx);
                editor.type_text("x", window, cx);
                assert_eq!((editor.text().as_str(), editor.icon_widths(cx).len()), ("x", 0));
            })
            .unwrap();
    }
}
