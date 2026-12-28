// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/impl/ActionPanel.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/DefaultTabPainterAdapter.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBDefaultTabPainter.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBDefaultTabsBorder.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/TabLabel.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/themes/TabTheme.kt

//! How the tabs are drawn.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Edges, FontWeight, Hsla, IntoElement, MouseButton, Pixels, Render, SharedString, Size, Window, div,
    point, prelude::*, px, size,
};

use super::arrange::{Arrangements, Places};
use super::drop::{DropLabels, DropLayout, drop_label};
use super::hidden::HiddenTab;
use super::input::Stage;
use super::label::{ActionsPosition, LabelFade, LabelGeometry, LabelParts, LabelRules, LabelState, MAX_PINNED_WIDTH, fadeout};
use super::layout::TabsLayout;
use super::rows::Place;
use super::side_divider::side_divider;
use super::tab::TabInfo;
use super::{JbTabs, TabsPosition};
use crate::action_button::ActionButton;
use crate::action_toolbar::{self, EXPAND_ICON, insets};
use crate::colored_text::{CellFont, Fragment, fragments, fragments_width};
use crate::current_theme::editor_tabs;
use crate::help_tooltip::HelpTooltip;
use crate::hover::Hover;
use crate::list_popup::ListEntry;
use crate::size_aware::with_allocation;
use crate::{ActiveTheme as _, Theme, islands_tab, java2d};

/// `JBTabsImpl.createDefaultDecoration`: around a label, around what is in it, and between its icon and text.
const LABEL_INSETS: Edges<Pixels> = Edges { top: px(5.), right: px(8.), bottom: px(5.), left: px(8.) };
const CONTENT_INSETS: (Pixels, Pixels) = (px(4.), px(4.));
const ICON_GAP: Pixels = px(4.);
/// `SimpleColoredComponent`'s border around its text.
const TEXT_BORDER: i32 = 1;
/// A tab's button.
const BUTTON: f32 = 16.;
/// `TabInfo.DEFAULT_ALERT_ICON`, and the `AlertIcon`'s shift of it.
const ALERT_ICON: &str = crate::icons::nodes::TAB_ALERT;
const ALERT_SHIFT: f32 = -6.;

/// `DefaultTabTheme`.
fn background(theme: &Theme) -> Hsla {
    theme.color_or("DefaultTabs.background", if theme.is_dark() { 0x3C3F41 } else { 0xECECEC })
}

fn border_color(theme: &Theme) -> Hsla {
    theme.color_chain(&["DefaultTabs.borderColor", "Borders.color"], 0x393B40)
}

fn underline_height(theme: &Theme) -> f32 {
    theme.int("DefaultTabs.underlineHeight", 3) as f32
}

fn underline_color(theme: &Theme) -> Hsla {
    theme.color_or("DefaultTabs.underlineColor", if theme.is_dark() { 0x4A88C7 } else { 0x4083C9 })
}

/// Where everything went the last time.
pub(super) struct LaidOut {
    pub bounds: Bounds<Pixels>,
    pub position: TabsPosition,
    /// The labels' tabs.
    pub ids: Vec<SharedString>,
    /// The label among them for a tab that is dragged over them.
    pub target: Option<usize>,
    pub layout: TabsLayout,
    pub places: Places,
    /// Each label's own places.
    along: Vec<Option<Place>>,
    /// Each label's buttons, from its start.
    pub buttons: Vec<Option<Range<f32>>>,
    geometries: Vec<LabelGeometry>,
}

impl LaidOut {
    pub fn is_side(&self) -> bool {
        self.position.is_side()
    }

    /// From where to where the tabs can go along their rows, and those rows' start across, their size together and the size of one.
    pub fn rows(&self) -> (Range<f32>, (f32, f32, f32)) {
        let header = self.places.header;
        let row = self.places.labels.iter().flatten().next().map_or(header.size, |label| label.size);
        if self.is_side() {
            (header.origin.y..header.origin.y + header.size.height, (header.origin.x, header.size.width, row.width))
        } else {
            (header.origin.x..header.origin.x + header.size.width, (header.origin.y, header.size.height, row.height))
        }
    }

    /// The labels out of view, or cut off by more than a little.
    pub fn hidden(&self) -> Vec<usize> {
        let labels = (0..self.ids.len()).filter(|&label| Some(label) != self.target);
        labels.filter(|&label| self.layout.is_hidden(label, self.along[label].as_ref())).collect()
    }

    /// The labels for something that is dropped on them.
    pub fn drop_labels(&self) -> DropLabels {
        DropLabels {
            layout: match self.layout {
                TabsLayout::Rows(_) => DropLayout::Rows,
                TabsLayout::Single(_) if self.is_side() => DropLayout::Column,
                TabsLayout::Single(_) => DropLayout::Row,
            },
            labels: self.places.labels.clone(),
            target: self.target,
            header: self.places.header,
            buttons: self.places.more.into_iter().collect(),
            size: self.bounds.size.map(f32::from),
        }
    }
}

impl TabInfo {
    /// Its text, with `color` for what has none of its own.
    fn pieces(&self, color: Hsla) -> Vec<Fragment> {
        let piece = |(piece, is_own): &(Fragment, bool)| {
            let color = if *is_own && self.enabled { piece.color } else { color };
            Fragment { color, ..piece.clone() }
        };
        self.text.iter().map(piece).collect()
    }
}

impl JbTabs {
    pub(super) fn geometry(tab: &TabInfo, window: &Window, cx: &App) -> LabelGeometry {
        let metrics = CellFont::label(cx.theme().ui_font_size, cx).metrics(FontWeight::NORMAL, cx);
        let icon = tab.icon.as_ref().map(|icon| icon.size(window, cx));
        let content = (metrics.height + 2 * TEXT_BORDER).max(icon.map_or(0, |icon| icon.height as i32));
        let parts = LabelParts {
            height: px(content as f32) + LABEL_INSETS.top + LABEL_INSETS.bottom,
            insets: LABEL_INSETS,
            content: CONTENT_INSETS,
            icon_gap: ICON_GAP,
            actions: if tab.actions.is_empty() { ActionsPosition::None } else { ActionsPosition::Right },
            trailing: px(tab.actions.len() as f32 * BUTTON),
            text_width: px(fragments_width(&tab.pieces(gpui::black()), window, cx)),
            icon: icon.map(|icon| icon.map(px)),
            icon_at_end: tab.icon_at_end,
        };
        LabelGeometry::new(parts, &metrics)
    }

    /// `infoToForeToolbar` and `infoToToolbar` of the selected tab: the sizes that they prefer, and the least one of the second.
    fn beside(&self, window: &mut Window, cx: &mut App) -> (Option<Size<f32>>, Option<Size<f32>>, f32) {
        let Some(tab) = self.selected_tab() else { return (None, None, 0.) };
        let toolbar = tab.toolbar.as_ref().map(|toolbar| toolbar(window, cx));
        let theme = cx.theme();
        let vertical = self.options.side.vertical;
        let toolbar = toolbar.map(|toolbar| {
            let around = insets(theme);
            let preferred = if vertical {
                size(action_toolbar::vertical_width(theme), 0.)
            } else {
                size(toolbar.preferred_width(theme), action_toolbar::height(theme))
            };
            (preferred, EXPAND_ICON + around.left + around.right)
        });
        let side = tab.side.as_ref().map(|side| (side.size, side.size.width));
        let after = match (toolbar, side) {
            (Some((toolbar, least)), Some((side, side_least))) => {
                Some((size(toolbar.width + side.width, toolbar.height.max(side.height)), least + side_least))
            }
            (toolbar, side) => toolbar.or(side),
        };
        (tab.fore_side.as_ref().map(|side| side.size), after.map(|(size, _)| size), after.map_or(0., |(_, least)| least))
    }

    /// Finds everything's place.
    pub(super) fn lay_out(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown();
        let mut geometries: Vec<_> = shown.iter().map(|&index| Self::geometry(&self.tabs[index], window, cx)).collect();
        let mut ids: Vec<_> = shown.iter().map(|&index| self.tabs[index].id.clone()).collect();
        let mut pinned: Vec<_> = shown.iter().map(|&index| self.tabs[index].pinned).collect();
        let target = self.dropping.as_ref().filter(|_| !ids.is_empty()).and_then(|dropping| Some((dropping, dropping.place(&ids)?)));
        let target = target.map(|(dropping, target)| {
            geometries.insert(target, Self::geometry(&dropping.tab, window, cx));
            // It may be one of the tabs, which have their own.
            ids.insert(target, SharedString::from(format!("{} dragged over", dropping.tab.id)));
            pinned.insert(target, dropping.tab.pinned);
            target
        });
        let (before, after, after_least) = self.beside(window, cx);
        let arrangements = Arrangements {
            size: bounds.size.map(f32::from),
            position: self.options.position,
            single_row: self.options.single_row,
            hides_tabs: self.options.hide_tabs,
            side: self.options.side,
            first_tab: self.options.first_tab_offset,
            side_limit: self.side_limit,
            labels: geometries
                .iter()
                .zip(pinned)
                .map(|(label, pinned)| {
                    size(if pinned { label.width.min(MAX_PINNED_WIDTH) } else { label.width }.into(), label.height.into())
                })
                .collect(),
            target,
            title: self.title.as_ref().map(|title| title.size(window, cx)),
            before,
            after,
            after_least,
        };
        let layout = arrangements.layout();
        let selected = self.selected.as_ref().and_then(|selected| ids.iter().position(|id| id == selected));
        let offset = match layout {
            TabsLayout::Single(_) if !self.options.hide_tabs => {
                let (active, handle) = (self.focus.contains_focused(window, cx), self.handle.clone());
                self.scroll.update(&layout, selected, (active, false), &handle, |tabs: &mut Self| Some(&mut tabs.scroll), cx)
            }
            _ => 0.,
        };
        let buttons = geometries.iter().map(|label| {
            let start = f32::from(label.close_x);
            (label.trailing > px(0.)).then(|| start..start + f32::from(label.trailing))
        });
        self.laid_out = Some(LaidOut {
            bounds,
            position: self.options.position,
            along: layout.places(offset),
            places: arrangements.places(&layout, offset),
            buttons: buttons.collect(),
            ids,
            target,
            layout,
            geometries,
        });
    }

    /// Where the tabs and their content are in the window.
    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.laid_out.as_ref().map(|laid_out| laid_out.bounds)
    }

    /// Where a tab's label is in the window.
    pub fn label_bounds(&self, id: &str) -> Option<Bounds<Pixels>> {
        let laid_out = self.laid_out.as_ref()?;
        let label = laid_out.ids.iter().position(|other| other == id)?;
        Some(laid_out.places.labels[label]?.map(px) + laid_out.bounds.origin)
    }

    fn draw(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.lay_out(bounds, window, cx);
        let Some(laid_out) = &self.laid_out else { return gpui::Empty.into_any_element() };
        if laid_out.ids.is_empty() {
            return self.draw_empty(cx);
        }
        let active = self.focus.contains_focused(window, cx);
        let theme = cx.theme();
        let place = |rect: Bounds<f32>| {
            div().absolute().left(px(rect.origin.x)).top(px(rect.origin.y)).w(px(rect.size.width)).h(px(rect.size.height))
        };
        let places = &laid_out.places;
        // A scrolled column's first tab, and its line, may be outside.
        let line = places.line.filter(|_| self.options.show_border);
        let line = line.map(|line| div().absolute().size_full().overflow_hidden().child(place(line).bg(border_color(theme))));
        let separator = places.separator.map(|line| place(line).bg(border_color(theme)));
        // `moveDraggedTabLabel`.
        let dragged = self.drag.as_ref().and_then(|drag| match &drag.stage {
            Stage::Along(along) => Some((&drag.id, along.start)),
            _ => None,
        });
        let mut labels = vec![];
        for (label, rect) in places.labels.iter().enumerate() {
            if laid_out.target == Some(label) {
                // `TabLabel.paint`: over the content it only takes the room. It was added last (`startDropOver`).
                let shows = rect.filter(|_| self.dropping.as_ref().is_some_and(|dropping| dropping.side.is_none()));
                labels.extend(shows.map(|rect| (None, place(rect).child(drop_label(rect.size.map(px), theme)).into_any_element())));
                continue;
            }
            let (Some(rect), Some(tab)) = (rect, self.tab(&laid_out.ids[label])) else { continue };
            let mut rect = *rect;
            if let Some((_, start)) = dragged.filter(|(id, _)| **id == tab.id) {
                *(if laid_out.is_side() { &mut rect.origin.y } else { &mut rect.origin.x }) = start;
            }
            let is_cut_before =
                laid_out.along[label].as_ref().is_some_and(|along| !laid_out.is_side() && along.along.start < rect.origin.x);
            let stacking = self.stack.iter().position(|id| *id == tab.id);
            labels.push((stacking, self.draw_label(tab, &laid_out.geometries[label], rect, is_cut_before, active, window, cx)));
        }
        labels.sort_by_key(|(stacking, _)| std::cmp::Reverse(*stacking));
        let labels = labels.into_iter().map(|(_, label)| label);
        let more = places.more.map(|more| {
            let show = cx.listener(|tabs, _, window, cx| tabs.show_hidden_tabs(None, window, cx));
            place(more).child(ActionButton::new("tabs-list", "expui/general/chevronDownLarge.svg").action("TabList", None).on_click(show))
        });
        let title = places.title.zip(self.title.as_ref()).map(|(rect, title)| place(rect).child(title.draw(window, cx)));
        let (before, after, content) = (places.before, places.after, places.content);
        let (header, is_single) = (self.header_area(laid_out), matches!(laid_out.layout, TabsLayout::Single(_)));
        // The wheel over the tabs scrolls them.
        let wheel = div().id("tabs-wheel").size_full().track_scroll(&self.handle);
        let most = px(laid_out.layout.most().max(self.scroll.offset));
        let wheel = if laid_out.is_side() {
            wheel.overflow_y_scroll().child(div().w_full().h(px(header.size.height) + most))
        } else {
            wheel.overflow_x_scroll().child(div().h_full().w(px(header.size.width) + most))
        };
        let wheel = place(header).children((is_single && !self.options.hide_tabs).then_some(wheel));
        let wheel = wheel
            .id("tabs-area")
            .on_mouse_move(cx.listener(|tabs, event: &gpui::MouseMoveEvent, _, _| {
                if !event.dragging() {
                    tabs.scroll.enter();
                }
            }))
            .on_hover(cx.listener(|tabs, over: &bool, _, cx| {
                if !over && tabs.scroll.inside {
                    tabs.scroll.inside = false;
                    tabs.scroll.set_recently_active(|tabs: &mut Self| Some(&mut tabs.scroll), cx);
                }
            }));
        let before = before.zip(self.selected_tab().and_then(|tab| tab.fore_side.clone()));
        let before = before.map(|(rect, side)| place(rect).overflow_hidden().child((side.draw)(rect.size, window, cx)));
        let after = after.and_then(|rect| Some(place(rect).overflow_hidden().child(self.draw_after(rect.size, window, cx)?)));
        let inner = self.options.inner_insets;
        let content = place(content).track_focus(&self.page).overflow_hidden();
        let content = content.pt(px(inner.top)).pr(px(inner.right)).pb(px(inner.bottom)).pl(px(inner.left));
        let content = content.children(self.selected_tab().and_then(|tab| tab.content.clone()));
        let labels = div().absolute().size_full().overflow_hidden().children(labels);
        let divider = (laid_out.is_side() && !self.options.hide_tabs).then(|| {
            let (tabs, room) = (cx.weak_entity(), f32::from(bounds.size.width));
            side_divider("tabs-divider", header.size.width, room, self.options.position == TabsPosition::Right, move |limit, by, cx| {
                let _ = tabs.update(cx, |tabs, cx| tabs.drag_side_limit(limit, by, cx));
            })
        });
        div()
            .relative()
            .size_full()
            .child(wheel)
            .children(line)
            .children((!self.options.hide_tabs).then_some(labels))
            .children(more)
            .children(title)
            .children(before)
            .children(after)
            .children(separator)
            .child(content)
            .children(divider)
            .into_any_element()
    }

    /// `isInsideTabsArea`: the tabs' side, up to the end of the tabs.
    fn header_area(&self, laid_out: &LaidOut) -> Bounds<f32> {
        let (all, header) = (laid_out.bounds.size.map(f32::from), laid_out.places.header);
        match self.options.position {
            TabsPosition::Top | TabsPosition::Bottom => Bounds::new(point(0., header.origin.y), size(all.width, header.size.height)),
            TabsPosition::Left | TabsPosition::Right => Bounds::new(point(header.origin.x, 0.), size(header.size.width, all.height)),
        }
    }

    /// `emptyText`, in the middle of it all.
    fn draw_empty(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let text = self.options.empty_text.clone().map(|text| {
            let metrics = CellFont::label(theme.ui_font_size, cx).metrics(FontWeight::NORMAL, cx);
            div().text_size(theme.ui_font_size).line_height(metrics.line_height()).text_color(editor_tabs::foreground(theme)).child(text)
        });
        div().size_full().flex().items_center().justify_center().children(text).into_any_element()
    }

    /// The selected tab's toolbar and side component (`JBTabsImpl.Toolbar`): the second one at the end, as wide as it likes.
    fn draw_after(&self, room: Size<f32>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let tab = self.selected_tab()?;
        let vertical = self.options.side.vertical;
        let toolbar = tab.toolbar.as_ref().map(|toolbar| {
            let toolbar = toolbar(window, cx);
            if vertical { toolbar.vertical() } else { toolbar.height(room.height) }
        });
        let side = tab.side.as_ref().map(|side| {
            let width = if toolbar.is_some() { side.size.width.min(room.width) } else { room.width };
            div().flex_none().w(px(width)).h_full().child((side.draw)(size(width, room.height), window, cx))
        });
        let toolbar = toolbar.map(|toolbar| div().flex_1().min_w_0().h_full().child(toolbar));
        Some(div().size_full().flex().children(toolbar).children(side).into_any_element())
    }

    /// `TabLabel`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_label(
        &self,
        tab: &TabInfo,
        geometry: &LabelGeometry,
        rect: Bounds<f32>,
        is_cut_before: bool,
        active: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let id = tab.id.clone();
        let part = |part: &str| SharedString::from(format!("{part}-{id}"));
        let side = self.options.position.is_side();
        let selected = self.selected.as_ref() == Some(&id);
        // `isHoveredTab`: also while its menu is open. A dragged one stays the hovered one.
        let dragged = self.drag.as_ref().filter(|drag| !matches!(drag.stage, Stage::Pressed));
        let hovered = match dragged {
            Some(drag) => drag.id == id,
            None => self.hovered.as_ref() == Some(&id) || self.context_menu.is_open() && self.menu_tab.as_ref() == Some(&id),
        };
        let hover = if hovered { Hover::Shown } else { Hover::Hidden };
        let width = px(rect.size.width);
        let state = LabelState { pinned: tab.pinned, hovered, selected };
        let is_scrollable = side || self.options.single_row;
        let rules = LabelRules {
            single_row: is_scrollable,
            keeps_places: is_scrollable && !tab.pinned && (!hovered || !side),
            button: geometry.trailing,
        };
        let layout = geometry.layout((side || width < geometry.width).then_some(width), rules, state);
        let geometry = geometry.clone().fitted(&layout);
        // `TabLabelLayout.setRightAlignment`: one that is cut off at its start keeps its end in view.
        let shift = if is_cut_before { (geometry.width - width).max(px(0.)) } else { px(0.) };
        // `getActiveTextColor`.
        let color = if !tab.enabled {
            theme.color_or("Component.infoForeground", 0x868A91)
        } else if selected {
            theme.color_chain(&["DefaultTabs.underlinedTabForeground", "Label.foreground"], 0xDFE1E5)
        } else {
            editor_tabs::foreground(theme)
        };
        // `paintFadeout`.
        let (border, height) = (editor_tabs::TOP_BORDER, geometry.height);
        let under = if selected { px(underline_height(theme)) } else { border };
        let whole = (background(theme), border, height - border - under - border * 2.);
        let cut = px(-rect.origin.x);
        let start_fade = (rules.single_row && !side && cut > px(0.) && cut < width).then(|| fadeout(cut, true, whole.0, whole.1, whole.2));
        let fade = layout.fade.filter(|_| !is_cut_before).map(|fade| match fade {
            LabelFade::Text => {
                let color = islands_tab::composed_background(active, hovered, selected, tab.color, theme);
                let left = layout.text_end - editor_tabs::FADEOUT_WIDTH;
                fadeout(left, false, color, geometry.component_y - px(TEXT_BORDER as f32), geometry.component_height + px(2.))
            }
            LabelFade::Label => fadeout(layout.width - editor_tabs::FADEOUT_WIDTH, false, whole.0, whole.1, whole.2),
        });
        let alert = tab.alert.filter(|alert| alert.is_shown);
        let icon = tab.icon.as_ref().map(|icon| {
            let mark = alert.map(|_| alert_mark(tab).left(px(ALERT_SHIFT)).top_0());
            let icon = div().relative().overflow_hidden().child(icon.draw(false)).children(mark);
            icon.absolute().left(geometry.icon_x).top(geometry.icon_y)
        });
        let name = div().absolute().left(geometry.text_x).top(geometry.text_top).h(geometry.text_line_height);
        let name = name.line_height(geometry.text_line_height).child(fragments(tab.pieces(color), window, cx));
        let content = div().absolute().left(-shift).top_0().bottom_0().w(layout.text_end).overflow_hidden().children(icon).child(name);
        // `overlaidIcon`: without an icon the mark goes over the text's start.
        let overlaid = alert.filter(|_| tab.icon.is_none()).map(|_| {
            let start = geometry.insets.left + geometry.content.0 - px(BUTTON / 2. - ALERT_SHIFT);
            alert_mark(tab).left(start).top(((height - px(BUTTON)) / 2.).floor())
        });
        let pill = islands_tab::pill(height, side, active, selected, tab.color, hover, theme);
        let pill =
            div().absolute().left(-shift).top_0().bottom_0().w(if shift > px(0.) { geometry.width } else { layout.pill_width }).child(pill);
        let buttons = layout.close_x.map(|start| {
            self.draw_buttons(
                tab,
                start - shift,
                LABEL_INSETS.top + ((height - LABEL_INSETS.top - LABEL_INSETS.bottom - px(BUTTON)) / 2.).floor(),
                hovered,
            )
        });
        // `TabLabel.paintChildren`: around the icon and the text.
        let is_focusable = self.options.focusable_tabs && selected;
        let frame = (is_focusable && self.label_focus.is_focused(window) && window.is_window_active()).then(|| {
            // Islands Dark has no color for it, and IntelliJ takes the selection's of the system.
            let color = theme.color_chain(&["Tree.selectionBorderColor", "Component.focusColor"], 0x3574F0);
            let start = LABEL_INSETS.left + CONTENT_INSETS.0;
            let frame = gpui::canvas(|_, _, _| (), move |bounds, _, window, _| java2d::dotted_rectangle(bounds, color, window));
            let width = layout.text_end.min(geometry.close_x - geometry.content.1) - start;
            let (top, height) = (geometry.component_y - px(TEXT_BORDER as f32), geometry.component_height + px(2. * TEXT_BORDER as f32));
            frame.absolute().left(start - shift).top(top).w(width).h(height)
        });
        let label = div()
            .id(part("tab"))
            .absolute()
            .left(px(rect.origin.x))
            .top(px(rect.origin.y))
            .w(width)
            .h(px(rect.size.height))
            .when(layout.is_cut, |label| label.overflow_hidden())
            .child(pill)
            .child(content)
            .children(buttons.into_iter().flatten())
            .children(overlaid)
            .children(start_fade)
            .children(fade)
            .children(frame)
            .when(is_focusable, |label| label.track_focus(&self.label_focus).on_key_down(cx.listener(Self::label_key)))
            .on_hover({
                let id = id.clone();
                cx.listener(move |tabs, over: &bool, _, cx| {
                    if *over {
                        tabs.hovered = Some(id.clone());
                    } else {
                        tabs.hovered.take_if(|hovered| *hovered == id);
                    }
                    cx.notify();
                })
            })
            .on_mouse_down(MouseButton::Left, {
                let id = id.clone();
                cx.listener(move |tabs, event: &gpui::MouseDownEvent, _, cx| tabs.press(&id, event, cx))
            })
            .on_mouse_down(MouseButton::Middle, {
                let id = id.clone();
                cx.listener(move |tabs, _, _, _| tabs.closing = Some(id.clone()))
            })
            .on_mouse_down(MouseButton::Right, {
                let id = id.clone();
                cx.listener(move |tabs, event: &gpui::MouseDownEvent, window, cx| tabs.show_menu(&id, event.position, window, cx))
            })
            .on_mouse_up(MouseButton::Left, {
                let id = id.clone();
                cx.listener(move |tabs, _, _, cx| tabs.release_closing(Some(&id), cx))
            })
            .on_mouse_up(MouseButton::Middle, {
                let id = id.clone();
                cx.listener(move |tabs, _, _, cx| tabs.release_closing(Some(&id), cx))
            });
        match &tab.tooltip {
            Some(tooltip) => HelpTooltip::new(tooltip.clone()).wrap(label, part("tab-tooltip")).into_any_element(),
            None => label.into_any_element(),
        }
    }

    /// `ActionPanel`: a tab's buttons, beside each other from `start` on.
    fn draw_buttons(&self, tab: &TabInfo, start: Pixels, top: Pixels, hovered: bool) -> Vec<AnyElement> {
        let button = |(index, action): (usize, &super::TabAction)| {
            let id = SharedString::from(format!("tab-button-{}-{index}", tab.id));
            let press = action.on_press.clone();
            let icon = swapped_icon(action.icon.clone(), action.hovered_icon.clone(), id.clone());
            let button = div()
                .id(id.clone())
                .group(id.clone())
                .absolute()
                .left(start + px(index as f32 * BUTTON))
                .top(top)
                .size(px(BUTTON))
                .when(!self.options.hide_actions || hovered, |button| button.child(icon))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |event, window, cx| press(event, window, cx));
            let tooltip = SharedString::from(format!("{id}-tooltip"));
            HelpTooltip::new(action.text.clone()).wrap(button, tooltip).into_any_element()
        };
        tab.actions.iter().enumerate().map(button).collect()
    }

    /// A row of the hidden tabs' popup.
    pub(super) fn hidden_row(&self, tab: &TabInfo, position: usize, window: &Window, cx: &Context<Self>) -> ListEntry {
        let theme = cx.theme();
        let (tabs, main, id) = (cx.weak_entity(), window.window_handle(), tab.id.clone());
        let press = move |event: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            let (tabs, id, event) = (tabs.clone(), id.clone(), event.clone());
            // Not from within the popup, which closes.
            cx.defer(move |cx| {
                let _ = main
                    .update(cx, |_, window, cx| tabs.update(cx, |tabs, cx| tabs.press_hidden_button(&id, position, &event, window, cx)));
            });
        };
        // `getTabActionIcon`.
        let (icon, hovered) = if tab.pinned {
            ("expui/general/pin.svg", "expui/general/pin.svg")
        } else {
            ("expui/general/closeSmall.svg", "expui/general/closeSmallHovered.svg")
        };
        let draw = move |group: SharedString, _: &mut App| swapped_icon(icon.into(), Some(hovered.into()), group).into_any_element();
        let has_button = tab.pinned || !tab.actions.is_empty();
        let row = HiddenTab {
            id: tab.id.clone(),
            text: tab.pieces(editor_tabs::foreground(theme)),
            icon: tab.icon.clone(),
            is_selected: self.selected.as_ref() == Some(&tab.id),
            mark: Some((underline_height(theme), underline_color(theme))),
            color: tab.color,
            has_button_room: true,
            button_at_start: false,
            button: has_button.then(|| (Rc::new(draw) as _, Rc::new(press) as _)),
        };
        row.row(position, window, cx)
    }
}

/// An icon with another one in its place while the pointer is over the element with `group`.
fn swapped_icon(icon: SharedString, hovered: Option<SharedString>, group: SharedString) -> gpui::Div {
    let icon = div().child(crate::icon(icon).size(px(BUTTON)));
    let Some(hovered) = hovered else { return icon };
    let over = div().absolute().top_0().left_0().invisible().group_hover(group.clone(), |icon| icon.visible());
    let icon = icon.group_hover(group, |icon| icon.invisible());
    div().relative().child(icon).child(over.child(crate::icon(hovered).size(px(BUTTON))))
}

/// `TabInfo.getAlertIcon`.
fn alert_mark(tab: &TabInfo) -> gpui::Div {
    let icon = tab.alert_icon.clone().unwrap_or(ALERT_ICON.into());
    div().absolute().child(crate::icon(icon).size(px(BUTTON)))
}

impl Render for JbTabs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = cx.entity();
        let drawn = {
            let tabs = tabs.clone();
            with_allocation(move |bounds, window, cx| tabs.update(cx, |tabs, cx| tabs.draw(bounds, window, cx)))
        };
        div()
            .id(self.id.clone())
            .relative()
            .size_full()
            .track_focus(&self.focus)
            // A press doesn't focus the tabs.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_action(cx.listener(Self::perform_action))
            .child(drawn)
            .child(crate::mouse_drag::track_drag(tabs, Self::mouse_moved, Self::mouse_released))
            .children(self.context_menu.render(window))
    }
}
