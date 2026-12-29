// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTabbedPaneUI.java
// - platform/platform-api/src/com/intellij/ui/components/JBTabbedPane.java
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/components/TabbedPaneHeader.kt
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt (paintTab, calculateTabWidth)

//! Tabs with a page under each (`JBTabbedPane` with `DarculaTabbedPaneUI`), as the Islands themes draw them: a pill under the
//! selected tab and under the one the mouse is over.
//!
//! Tabs that don't fit into a row go into more rows, the selected tab's beside the page. With [`TabbedPane::scrolls`] they stay in
//! one, and a button at its end lists those that are hidden. [`TabbedPane::header`] is the tabs alone (`TabbedPaneHeader`).
//!
//! The pane keeps no selection: its owner gives it, and changes it when told of a choice.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, Edges, Element, ElementId, FocusHandle, GlobalElementId, InspectorElementId,
    InteractiveElement as _, IntoElement, KeyDownEvent, LayoutId, MouseButton, ParentElement as _, Pixels, Point, RenderOnce, SharedString,
    Styled as _, Window, div, point, prelude::FluentBuilder as _, px, size,
};

use crate::badge::AnyIcon;
use crate::button::Button;
use crate::help_tooltip::HelpTooltip;
use crate::popup_menu::{ActionTexts, ContextMenu, ItemLook, MenuEntry, MenuIcon, MenuItem};
use crate::text_metrics::{TextSource, java_string_width};
use crate::{ActiveTheme as _, FontMetrics, islands_tab};

/// `JBTabbedPane.insertTab`: the border of a tab's label, and the gap after its icon (`JLabel.getIconTextGap`).
const LABEL_BORDER: f32 = 1.;
const ICON_TEXT_GAP: f32 = 4.;
/// `DarculaTabbedPaneUI.getOffset`: the line between the tabs and the page.
const OFFSET: f32 = 1.;
/// `TabbedPane.tabRunOverlay`: how much of a row the next one covers.
const ROW_OVERLAY: f32 = 2.;
/// The button that lists the hidden tabs is as wide as Swing's two arrow buttons, which it stands in for.
const HIDDEN_TABS_BUTTON: f32 = 2. * 16.;

/// A tab's title and what comes with it.
#[derive(Clone)]
pub struct Tab {
    title: SharedString,
    icon: Option<AnyIcon>,
    tooltip: Option<SharedString>,
    enabled: bool,
}

impl Tab {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self { title: title.into(), icon: None, tooltip: None, enabled: true }
    }

    /// A file of an icon set, or a [`Badge`](crate::badge::Badge).
    pub fn icon(mut self, icon: impl Into<AnyIcon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// `setEnabledAt`: whether the tab can be chosen. It looks the same when it can't, as in IntelliJ.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// The side of the page the tabs are at (`JTabbedPane.setTabPlacement`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Placement {
    #[default]
    Top,
    Left,
    Bottom,
    Right,
}

impl Placement {
    /// Whether the tabs are one above the other.
    fn is_side(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    /// Whether the tabs come before the page.
    fn is_before(self) -> bool {
        matches!(self, Self::Top | Self::Left)
    }
}

type OnSelect = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The lines around the page (`contentBorderInsets`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageBorder {
    /// Between it and the tabs.
    #[default]
    Line,
    /// On all sides (`JTabbedPane.hasFullBorder`).
    Around,
    /// None (`JTabbedPane.hideContentBorder`). Scrolled tabs keep their line.
    None,
}

#[derive(IntoElement)]
pub struct TabbedPane {
    id: ElementId,
    style: Style,
    focus: Option<FocusHandle>,
    page: Option<AnyElement>,
    page_insets: Edges<Pixels>,
}

/// What the row of tabs is drawn from.
#[derive(Clone)]
struct Style {
    tabs: Rc<Vec<Tab>>,
    selected: usize,
    placement: Placement,
    border: PageBorder,
    scrolls: bool,
    header: bool,
    enabled: bool,
    focusable: bool,
    font_size: Option<Pixels>,
    on_select: Option<OnSelect>,
}

/// What a pane keeps between its frames.
struct State {
    focus: FocusHandle,
    /// How far the tabs are scrolled.
    scrolled: Rc<Cell<f32>>,
    /// Where the button for the hidden tabs is.
    button: Rc<Cell<Bounds<Pixels>>>,
    /// The tabs as laid out last, for the keys.
    strip: Rc<Cell<Option<Strip>>>,
    menu: ContextMenu,
    /// Around the page.
    page: FocusHandle,
    /// The tab whose page was shown last.
    shown: usize,
}

impl TabbedPane {
    pub fn new(id: impl Into<ElementId>, tabs: Vec<Tab>, selected: usize) -> Self {
        Self {
            id: id.into(),
            style: Style {
                tabs: Rc::new(tabs),
                selected,
                placement: Placement::Top,
                border: PageBorder::Line,
                scrolls: false,
                header: false,
                enabled: true,
                focusable: true,
                font_size: None,
                on_select: None,
            },
            focus: None,
            page: None,
            // `UIUtil.PANEL_SMALL_INSETS`.
            page_insets: Edges { top: px(5.), right: px(8.), bottom: px(5.), left: px(8.) },
        }
    }

    pub fn placement(mut self, placement: Placement) -> Self {
        self.style.placement = placement;
        self
    }

    pub fn border(mut self, border: PageBorder) -> Self {
        self.style.border = border;
        self
    }

    /// `JTabbedPane.SCROLL_TAB_LAYOUT`: one row of tabs, with a button for those that don't fit.
    pub fn scrolls(mut self) -> Self {
        self.style.scrolls = true;
        self
    }

    /// `tabbedPaneHeader`: the tabs alone, for a page shown elsewhere.
    pub fn header(mut self) -> Self {
        self.style.header = true;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.style.enabled = enabled;
        self
    }

    /// `setFocusable`: whether the tabs take the focus. They do by default.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.style.focusable = focusable;
        self
    }

    /// `setFont`: another size than the pane's own.
    pub fn font_size(mut self, size: Pixels) -> Self {
        self.style.font_size = Some(size);
        self
    }

    pub fn focus_handle(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// The selected tab's page.
    pub fn page(mut self, page: impl IntoElement) -> Self {
        self.page = Some(page.into_any_element());
        self
    }

    /// `JBTabbedPane.setTabComponentInsets`: the room around the page.
    pub fn page_insets(mut self, insets: Edges<Pixels>) -> Self {
        self.page_insets = insets;
        self
    }

    /// Told the tab the user chose.
    pub fn on_select(mut self, on_select: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.style.on_select = Some(Rc::new(on_select));
        self
    }

    /// `HeaderTabbedPaneUI.getTabsWidth`: how wide the tabs are in one row.
    pub fn width(&self, window: &impl TextSource, cx: &App) -> f32 {
        self.style.tab_sizes(window, cx).iter().map(|size| size.width).sum()
    }

    /// `HeaderTabbedPaneUI.getTabHeight`.
    pub fn header_height(cx: &App) -> f32 {
        cx.theme().int("TabbedPane.tabHeight", 32) as f32
    }
}

impl Style {
    /// `modifyFontSize`: a step smaller than other text, but not on Windows.
    fn font_size(&self, cx: &App) -> Pixels {
        let theme = cx.theme();
        let steps = if cfg!(target_os = "windows") { 0 } else { theme.int("TabbedPane.fontSizeOffset", -1) };
        self.font_size.unwrap_or_else(|| crate::fonts::relative_size(theme.ui_font_size, steps))
    }

    fn offset(&self) -> f32 {
        if self.header { 0. } else { OFFSET }
    }

    fn metrics(&self, cx: &App) -> FontMetrics {
        FontMetrics::new(&cx.theme().ui_font_family, self.font_size(cx), gpui::FontWeight::NORMAL, cx)
    }

    /// The size of a tab's label: its icon and its title in the border.
    fn label_size(&self, tab: &Tab, window: &impl TextSource, cx: &App) -> gpui::Size<f32> {
        let font = crate::fonts::ui_font(&cx.theme().ui_font_family);
        let text = f32::from(java_string_width(&tab.title, &font, self.font_size(cx), window));
        let height = self.metrics(cx).height as f32;
        let (width, height) = match tab.icon.as_ref().map(|icon| icon.size(window, cx)) {
            Some(icon) => (icon.width + ICON_TEXT_GAP + text, height.max(icon.height)),
            None => (text, height),
        };
        size(width + 2. * LABEL_BORDER, height + 2. * LABEL_BORDER)
    }

    /// `calculateTabWidth` and `calculateTabHeight`: the label in the tab's insets, its content no narrower and the tab no lower than
    /// the theme's least.
    fn tab_sizes(&self, window: &impl TextSource, cx: &App) -> Vec<gpui::Size<f32>> {
        let theme = cx.theme();
        let insets = theme.insets("TabbedPane.tabInsets", crate::Insets::new(0, 12, 0, 12));
        let (across, along) = (f32::from(insets.left + insets.right), f32::from(insets.top + insets.bottom));
        let least_content = theme.int("TabbedPane.tabContentMinWidth", 24) as f32;
        let least_height = TabbedPane::header_height(cx) - if self.scrolls { 0. } else { self.offset() };
        let labels = self.tabs.iter().map(|tab| self.label_size(tab, window, cx));
        labels.map(|label| size(label.width.max(least_content) + across, (label.height + along).max(least_height))).collect()
    }

    /// `getTabLabelShiftX` and `getTabLabelShiftY`: how far a tab's label is from its middle, which makes room for a line under the
    /// selected tab that the Islands themes don't draw.
    fn label_shift(&self, cx: &App) -> Point<f32> {
        if self.header {
            // `HeaderTabbedPaneUI.getTabLabelShiftY`.
            return point(0., 1.);
        }
        let line = cx.theme().int("TabbedPane.tabSelectionHeight", 3) as f32;
        let shift = ((line - if self.scrolls { 0. } else { self.offset() }) / 2.).trunc();
        match self.placement {
            Placement::Top => point(0., -shift),
            Placement::Bottom => point(0., shift),
            Placement::Left => point(-shift, 0.),
            Placement::Right => point(shift, 0.),
        }
    }

    fn selectable(&self, index: usize) -> bool {
        self.enabled && self.tabs.get(index).is_some_and(|tab| tab.enabled)
    }
}

/// Where the tabs are.
#[derive(Clone, Debug, PartialEq)]
struct Strip {
    /// Each tab, from the corner of the whole strip. Those of a scrolled one are where they show.
    tabs: Vec<Bounds<f32>>,
    rows: Vec<Range<usize>>,
    /// The row and the line between it and the page.
    size: gpui::Size<f32>,
    line: Bounds<f32>,
    /// The part of a strip with hidden tabs that shows tabs, and the button after it.
    hidden: Option<(gpui::Size<f32>, Bounds<f32>)>,
}

/// The tabs of each row, tabs `lengths` long in rows of `room`.
///
/// Rows are filled one after the other. Then, from the last row to the second, a row that ends well before the room does takes
/// tabs from the row before: "well before" is one and a quarter of the longest tab, and a quarter more for each tab it took.
fn rows(lengths: &[f32], room: f32) -> Vec<Range<usize>> {
    let mut rows: Vec<Range<usize>> = Vec::new();
    let mut end = 0.;
    for (index, length) in lengths.iter().enumerate() {
        match rows.last_mut() {
            Some(row) if end + length <= room => row.end = index + 1,
            _ => {
                rows.push(index..index + 1);
                end = 0.;
            }
        }
        end += length;
    }
    let longest = lengths.iter().copied().fold(0., f32::max);
    for row in (1..rows.len()).rev() {
        let mut free = 1.25;
        while rows[row - 1].len() > 1 && lengths[rows[row].clone()].iter().sum::<f32>() < room - (longest * free).trunc() {
            rows[row - 1].end -= 1;
            rows[row].start -= 1;
            free += 0.25;
        }
    }
    rows
}

/// The lengths of a row's tabs drawn out to fill `room`, each in proportion.
fn stretched(lengths: &[f32], room: f32) -> Vec<f32> {
    let total: f32 = lengths.iter().sum();
    let mut left = room;
    let last = lengths.len() - 1;
    let stretch = |(index, length): (usize, &f32)| {
        let length = if index == last { left } else { (length * room / total).round() };
        left -= length;
        length
    };
    lengths.iter().enumerate().map(stretch).collect()
}

impl Strip {
    /// Lays out tabs of `sizes` in `room` along the pane's side; `scrolled` is moved so that the selected tab shows.
    fn new(sizes: &[gpui::Size<f32>], room: f32, style: &Style, scrolled: &Cell<f32>) -> Self {
        let side = style.placement.is_side();
        let along = |size: &gpui::Size<f32>| if side { size.height } else { size.width };
        // Tabs are as thick as the thickest.
        let thick = sizes.iter().map(|size| if side { size.width } else { size.height }).fold(0., f32::max);
        let lengths: Vec<f32> = if side {
            // ...and those at a side as long as the longest (`BasicTabbedPaneUI.maxTabHeight`).
            let longest = sizes.iter().map(along).fold(0., f32::max);
            vec![longest; sizes.len()]
        } else {
            sizes.iter().map(along).collect()
        };
        let total: f32 = lengths.iter().sum();
        let place = |start: f32, across: f32, length: f32, thick: f32| {
            if side {
                Bounds::new(point(across, start), size(thick, length))
            } else {
                Bounds::new(point(start, across), size(length, thick))
            }
        };
        let whole = |across: f32| if side { size(across, room) } else { size(room, across) };

        if style.scrolls {
            let shown = if total > room { (room - HIDDEN_TABS_BUTTON).max(0.) } else { room };
            let starts: Vec<f32> = lengths.iter().scan(0., |end, length| Some(std::mem::replace(end, *end + length))).collect();
            // `ensureSelectedTabIsVisible`.
            if let (Some(start), Some(length)) = (starts.get(style.selected), lengths.get(style.selected)) {
                let at = scrolled.get();
                let at = if *start < at || *length > shown { *start } else { at.max(start + length - shown) };
                scrolled.set(at.min(total - shown).max(0.));
            }
            let tabs = starts.iter().zip(&lengths).map(|(start, length)| place(start - scrolled.get(), 0., *length, thick)).collect();
            let hidden = (total > room).then(|| {
                let tabs = if side { size(thick, shown) } else { size(shown, thick) };
                (tabs, place(shown, 0., HIDDEN_TABS_BUTTON, thick))
            });
            return Self {
                tabs,
                rows: std::iter::once(0..sizes.len()).collect(),
                size: whole(thick),
                // `paintTabArea`: at the strip's lower or right edge, whichever side the page is.
                line: place(0., thick - OFFSET, shown, OFFSET),
                hidden,
            };
        }

        let rows = rows(&lengths, room);
        let step = thick - ROW_OVERLAY;
        let area = rows.len() as f32 * step + ROW_OVERLAY;
        let line = if style.border == PageBorder::None { 0. } else { style.offset() };
        let selected = rows.iter().position(|row| row.contains(&style.selected)).unwrap_or(0);
        let mut tabs = Vec::with_capacity(sizes.len());
        for (index, row) in rows.iter().enumerate() {
            let lengths = if rows.len() > 1 { stretched(&lengths[row.clone()], room) } else { lengths[row.clone()].to_vec() };
            // The selected tab's row is beside the page, the ones after it follow outwards.
            let outwards = (index + rows.len() - selected) % rows.len();
            let across =
                if style.placement.is_before() { (rows.len() - 1 - outwards) as f32 * step } else { line + outwards as f32 * step };
            let mut start = 0.;
            for length in lengths {
                tabs.push(place(start, across, length, thick));
                start += length;
            }
        }
        let line_at = if style.placement.is_before() { area } else { 0. };
        Self { tabs, rows, size: whole(area + line), line: place(0., line_at, room, line), hidden: None }
    }

    /// The tab before or after `from` that can be chosen, going round the tabs of its row (`selectNextTabInRun`).
    fn in_row(&self, from: usize, forward: bool, selectable: impl Fn(usize) -> bool) -> Option<usize> {
        let row = self.rows.iter().find(|row| row.contains(&from))?;
        let count = row.len();
        let step = if forward { 1 } else { count - 1 };
        (1..=count).map(|n| row.start + (from - row.start + n * step) % count).find(|index| selectable(*index))
    }

    /// The tab in the row `outwards` or inwards of that of `from` at the middle of `from`, or the first after it that can be chosen
    /// (`selectAdjacentRunTab`).
    fn in_next_row(&self, from: usize, outwards: bool, side: bool, selectable: impl Fn(usize) -> bool) -> Option<usize> {
        let count = self.rows.len();
        let row = self.rows.iter().position(|row| row.contains(&from))?;
        if count < 2 {
            return None;
        }
        let row = &self.rows[(row + if outwards { 1 } else { count - 1 }) % count];
        let span = |index: usize| {
            let tab = self.tabs[index];
            if side { (tab.top(), tab.bottom()) } else { (tab.left(), tab.right()) }
        };
        let (start, end) = span(from);
        let middle = ((start + end) / 2.).trunc();
        let at = row.clone().find(|index| middle < span(*index).1).unwrap_or(row.end - 1);
        (0..self.tabs.len()).map(|n| (at + n) % self.tabs.len()).find(|index| selectable(*index))
    }

    /// The tabs that don't show whole.
    fn hidden_tabs(&self) -> Vec<usize> {
        let Some((shown, _)) = &self.hidden else { return Vec::new() };
        let whole = |tab: &Bounds<f32>| tab.left() >= 0. && tab.top() >= 0. && tab.right() <= shown.width && tab.bottom() <= shown.height;
        (0..self.tabs.len()).filter(|index| !whole(&self.tabs[*index])).collect()
    }
}

/// Where a key goes from the selected tab (`BasicTabbedPaneUI`'s actions).
fn target(key: &str, strip: &Strip, style: &Style) -> Option<usize> {
    let side = style.placement.is_side();
    let selectable = |index: usize| style.selectable(index);
    // The rows after the selected one go away from the page.
    let next_row = |towards_start: bool| strip.in_next_row(style.selected, towards_start == style.placement.is_before(), side, selectable);
    let in_row = |forward: bool| strip.in_row(style.selected, forward, selectable);
    match (key, side) {
        ("left", false) | ("up", true) | ("pageup", _) => in_row(false),
        ("right", false) | ("down", true) | ("pagedown", _) => in_row(true),
        ("up", false) | ("left", true) => next_row(true),
        ("down", false) | ("right", true) => next_row(false),
        _ => None,
    }
}

impl State {
    /// `ShowHiddenTabsButton.fireActionPerformed`.
    fn show_hidden_tabs(&mut self, style: &Style, window: &mut Window, cx: &mut Context<Self>) {
        let strip = self.strip.take();
        let hidden = strip.as_ref().map(Strip::hidden_tabs).unwrap_or_default();
        self.strip.set(strip);
        let entry = |index: usize| {
            let tab = &style.tabs[index];
            let mut item = MenuItem::new(index.to_string(), tab.title.clone());
            item.icon = tab.icon.clone().map_or(MenuIcon::None, MenuIcon::from);
            MenuEntry::Item(item)
        };
        let entries = hidden.into_iter().map(entry).collect();
        let button = self.button.get();
        let on_select = style.on_select.clone();
        let choose = move |_: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            if let (Some(on_select), Ok(index)) = (on_select.clone(), id.parse()) {
                window.defer(cx, move |window, cx| on_select(index, window, cx));
            }
        };
        ContextMenu::show_with_look(self, |state| &mut state.menu, entries, ItemLook::PLAIN, button.bottom_left(), choose, window, cx);
    }
}

/// `requestFocusForVisibleComponent`: the page's first component is the next to get the focus, and without one the tabs keep it. A
/// page that had the focus hands it on like this when another is shown.
pub(crate) fn pass_focus_to_page(tabs: &FocusHandle, page: &FocusHandle, window: &mut Window, cx: &mut App) {
    window.focus(page, cx);
    window.focus_next(cx);
    if page.is_focused(window) || !page.contains_focused(window, cx) {
        window.focus(tabs, cx);
    }
}

impl RenderOnce for TabbedPane {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| State {
            focus: cx.focus_handle(),
            scrolled: Default::default(),
            button: Default::default(),
            strip: Default::default(),
            menu: ContextMenu::default(),
            page: cx.focus_handle(),
            shown: self.style.selected,
        });
        let (kept, strip) = (state.read(cx).focus.clone(), state.read(cx).strip.clone());
        let focus = self.focus.unwrap_or(kept).tab_stop(self.style.enabled && self.style.focusable);
        let menu = state.read(cx).menu.render(window);
        let page_focus = state.read(cx).page.clone();
        if std::mem::replace(&mut state.as_mut(cx).shown, self.style.selected) != self.style.selected
            && page_focus.contains_focused(window, cx)
        {
            let (focus, page) = (focus.clone(), page_focus.clone());
            window.defer(cx, move |window, cx| pass_focus_to_page(&focus, &page, window, cx));
        }
        let style = self.style;
        let row = TabRow { style: style.clone(), state, focus: focus.clone(), drawn: None };
        let theme = cx.theme();
        let side = style.placement.is_side();
        let keys = {
            let (style, focus, page_focus) = (style.clone(), focus.clone(), page_focus.clone());
            move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                let key = event.keystroke.key.as_str();
                let (modifiers, focused) = (event.keystroke.modifiers, focus.is_focused(window));
                let pages = matches!(key, "pageup" | "pagedown");
                match (modifiers.control && modifiers.number_of_modifiers() == 1, key) {
                    // `requestFocusForVisibleComponent`: the page's first component is the next to get the focus.
                    (true, "down") if focused => pass_focus_to_page(&focus, &page_focus, window, cx),
                    // `requestFocus`.
                    (true, "up") if style.focusable => window.focus(&focus, cx),
                    // The tabs' own keys, or those that work in the page as well.
                    (control, _) if (control && pages) || (focused && !modifiers.modified() && !pages) => {
                        let laid_out = strip.take();
                        let to = laid_out.as_ref().and_then(|strip| target(key, strip, &style));
                        strip.set(laid_out);
                        match (to, &style.on_select) {
                            (Some(to), Some(on_select)) if style.enabled => {
                                if to != style.selected {
                                    on_select(to, window, cx);
                                }
                            }
                            _ => return,
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }
        };
        let pane = div().id(self.id).relative().flex().on_key_down(keys).children(menu);
        if style.header {
            return pane.child(row);
        }
        let pane = pane.size_full().map(|pane| match style.placement {
            Placement::Top => pane.flex_col(),
            Placement::Bottom => pane.flex_col_reverse(),
            Placement::Left => pane.flex_row(),
            Placement::Right => pane.flex_row_reverse(),
        });
        let insets = self.page_insets;
        let page = div()
            .flex_1()
            .when(side, |page| page.h_full().min_w_0())
            .when(!side, |page| page.w_full().min_h_0())
            .overflow_hidden()
            .track_focus(&page_focus)
            .bg(theme.color_or("Panel.background", 0x2B2D30))
            .when(style.border == PageBorder::Around, |page| {
                // The tabs' line is the fourth.
                let page = page.border_1().border_color(content_area_color(theme));
                match style.placement {
                    Placement::Top => page.border_t_0(),
                    Placement::Bottom => page.border_b_0(),
                    Placement::Left => page.border_l_0(),
                    Placement::Right => page.border_r_0(),
                }
            })
            .pt(insets.top)
            .pr(insets.right)
            .pb(insets.bottom)
            .pl(insets.left)
            .children(self.page);
        pane.bg(theme.color_chain(&["TabbedPane.background", "Panel.background"], 0x2B2D30)).child(row).child(page)
    }
}

fn content_area_color(theme: &crate::Theme) -> gpui::Hsla {
    theme.color_or("TabbedPane.contentAreaColor", 0x323232)
}

/// The tabs, laid out in the room they get.
struct TabRow {
    style: Style,
    state: gpui::Entity<State>,
    focus: FocusHandle,
    drawn: Option<AnyElement>,
}

impl TabRow {
    fn draw(&self, strip: &Strip, window: &mut Window, cx: &mut App) -> AnyElement {
        let style = &self.style;
        let theme = cx.theme();
        let metrics = style.metrics(cx);
        let shift = style.label_shift(cx);
        let foreground = if style.enabled {
            theme.color_or("Label.foreground", 0xD1D3D9)
        } else {
            theme.color_chain(&["Label.disabledForeground", "Label.disabledText"], 0x5A5D63)
        };
        let at = |bounds: &Bounds<f32>| {
            div().absolute().left(px(bounds.left())).top(px(bounds.top())).w(px(bounds.size.width)).h(px(bounds.size.height))
        };
        let mut tabs = Vec::with_capacity(style.tabs.len());
        for (index, (tab, bounds)) in style.tabs.iter().zip(&strip.tabs).enumerate() {
            let group = SharedString::from(format!("tab-{index}"));
            let label = style.label_size(tab, window, cx);
            // The label in the middle of the tab, the halves whole.
            let label_x = ((bounds.size.width - label.width) / 2.).floor() + shift.x + LABEL_BORDER;
            let label_y = ((bounds.size.height - label.height) / 2.).floor() + shift.y + LABEL_BORDER;
            let content_height = label.height - 2. * LABEL_BORDER;
            let baseline = metrics.label_baseline(label_y as i32, content_height as i32);
            let icon = tab.icon.as_ref().map(|icon| (icon, icon.size(window, cx)));
            let text_x = label_x + icon.as_ref().map_or(0., |(_, size)| size.width + ICON_TEXT_GAP);
            let (height, selected) = (px(bounds.size.height), index == style.selected);
            let element = at(bounds)
                .id(("tab", index))
                .group(group.clone())
                // `IslandsUICustomization.paintTab`: the pill of an active tab, whether or not the pane has the focus.
                .child(islands_tab::pill(height, style.placement.is_side(), true, selected, None, group, theme))
                .children(icon.map(|(icon, size)| {
                    let top = label_y + ((content_height - size.height) / 2.).floor();
                    div().absolute().left(px(label_x)).top(px(top)).child(icon.draw(!style.enabled))
                }))
                .child(
                    div()
                        .absolute()
                        .left(px(text_x))
                        .top(metrics.top_for_baseline(baseline))
                        .line_height(metrics.line_height())
                        .text_size(style.font_size(cx))
                        .text_color(foreground)
                        .whitespace_nowrap()
                        .child(tab.title.clone()),
                )
                .when(style.selectable(index), |tab| {
                    let (focus, focusable, on_select) = (self.focus.clone(), style.focusable, style.on_select.clone());
                    // `BasicTabbedPaneUI.Handler.mousePressed`.
                    tab.on_mouse_down(MouseButton::Left, move |_, window, cx| match &on_select {
                        Some(on_select) if !selected => on_select(index, window, cx),
                        _ if focusable => window.focus(&focus, cx),
                        _ => {}
                    })
                });
            tabs.push(element);
        }
        let line = at(&strip.line).bg(content_area_color(theme));
        let with_tooltip = |(index, tab): (usize, gpui::Stateful<gpui::Div>)| match &style.tabs[index].tooltip {
            Some(tooltip) => HelpTooltip::new(tooltip.clone()).install_on(tab, ("tab-tooltip", index), window, cx),
            None => tab,
        };
        let tabs: Vec<_> = tabs.into_iter().enumerate().map(with_tooltip).collect();
        let strip_div = div()
            .relative()
            .w(px(strip.size.width))
            .h(px(strip.size.height))
            .when(style.focusable, |strip| strip.track_focus(&self.focus))
            // A press doesn't focus the tabs, but on the selected one.
            .on_any_mouse_down(|_, window, _| window.prevent_default());
        let Some((shown, button)) = &strip.hidden else {
            return strip_div.child(line).children(tabs).into_any_element();
        };
        let viewport = div().absolute().top_0().left_0().w(px(shown.width)).h(px(shown.height)).overflow_hidden();
        let (state, hidden_tabs) = (self.state.clone(), style.clone());
        let press = Button::icon("hidden-tabs", "expui/general/chevronDown.svg")
            .fixed_width(button.size.width)
            .laid_out_height(button.size.height)
            .on_click(move |_, window, cx| state.update(cx, |state, cx| state.show_hidden_tabs(&hidden_tabs, window, cx)));
        let tooltip = ActionTexts::message("messages.IdeBundle", "show.hidden.tabs", &[], cx).unwrap_or("Show Hidden Tabs".into());
        let press = at(button).id("hidden-tabs-place").child(press);
        let press = HelpTooltip::new(tooltip).install_on(press, "hidden-tabs-tooltip", window, cx);
        strip_div.child(viewport.child(line).children(tabs)).child(press).into_any_element()
    }
}

impl Element for TabRow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = self.style.clone();
        let sizes = style.tab_sizes(window, cx);
        let side = style.placement.is_side();
        let layout =
            window.request_measured_layout(gpui::Style { flex_shrink: 0., ..Default::default() }, move |known, available, _, _| {
                let room = |known: Option<Pixels>, available: AvailableSpace| match (known, available) {
                    (Some(known), _) => Some(f32::from(known)),
                    (None, AvailableSpace::Definite(available)) if !style.header => Some(f32::from(available)),
                    _ => None,
                };
                let all: f32 = sizes.iter().map(|size| if side { size.height } else { size.width }).sum();
                let room = if side { room(known.height, available.height) } else { room(known.width, available.width) };
                // How far it scrolls doesn't change its size.
                let strip = Strip::new(&sizes, room.unwrap_or(all), &style, &Cell::new(0.));
                size(px(strip.size.width), px(strip.size.height))
            });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let room = f32::from(if self.style.placement.is_side() { bounds.size.height } else { bounds.size.width });
        let sizes = self.style.tab_sizes(window, cx);
        let scrolled = self.state.read(cx).scrolled.clone();
        let strip = Strip::new(&sizes, room, &self.style, &scrolled);
        let mut drawn = self.draw(&strip, window, cx);
        drawn.prepaint_as_root(bounds.origin, bounds.size.map(AvailableSpace::Definite), window, cx);
        self.drawn = Some(drawn);
        let state = self.state.read(cx);
        if let Some((_, button)) = &strip.hidden {
            state.button.set(button.map(px) + bounds.origin);
        }
        state.strip.set(Some(strip));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(drawn) = &mut self.drawn {
            drawn.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    /// The widths of tabs named "General", "Code Style", "Inspections", "Compiler", "Debugger" and "Terminal".
    const MANY: [f32; 6] = [70., 88., 91., 76., 82., 75.];

    fn style(count: usize, placement: Placement, selected: usize) -> Style {
        let tabs = Rc::new(vec![Tab::new(""); count]);
        Style {
            tabs,
            selected,
            placement,
            border: PageBorder::Line,
            scrolls: false,
            header: false,
            enabled: true,
            focusable: true,
            font_size: None,
            on_select: None,
        }
    }

    fn counts(lengths: &[f32], room: f32) -> Vec<usize> {
        rows(lengths, room).iter().map(|row| row.len()).collect()
    }

    fn strip(room: f32, style: &Style) -> Strip {
        let widths = if style.placement.is_side() { [91.; 6] } else { MANY };
        let sizes: Vec<_> = widths.iter().map(|width| size(*width, if style.scrolls { 40. } else { 39. })).collect();
        Strip::new(&sizes, room, style, &Cell::new(0.))
    }

    /// As the reference build puts them.
    #[test]
    fn rows_take_tabs_from_the_row_before() {
        for (room, expected) in [
            (100., vec![1; 6]),
            (160., vec![2, 1, 2, 1]),
            (170., vec![2, 2, 2]),
            (250., vec![3, 3]),
            (360., vec![3, 3]),
            (370., vec![2, 4]),
            (480., vec![2, 4]),
            (490., vec![6]),
        ] {
            assert_eq!(counts(&MANY, room), expected, "{room}");
        }
        let nine = [48., 48., 119., 48., 82., 50., 48., 81., 91.];
        for (room, expected) in [
            (100., vec![2, 1, 1, 1, 2, 1, 1]),
            (160., vec![2, 1, 2, 2, 1, 1]),
            (180., vec![2, 2, 3, 2]),
            (220., vec![3, 3, 3]),
            (240., vec![3, 4, 2]),
            (300., vec![4, 3, 2]),
            (340., vec![3, 4, 2]),
            (460., vec![5, 4]),
            (480., vec![4, 5]),
            (600., vec![4, 5]),
            (620., vec![9]),
        ] {
            assert_eq!(counts(&nine, room), expected, "{room}");
        }
    }

    #[test]
    fn the_selected_row_is_beside_the_page() {
        let at = |strip: &Strip| strip.tabs.iter().map(|tab| (tab.left(), tab.top(), tab.size.width)).collect::<Vec<_>>();
        let first = strip(200., &style(6, Placement::Top, 0));
        assert_eq!(at(&first), [(0., 74., 89.), (89., 74., 111.), (0., 37., 109.), (109., 37., 91.), (0., 0., 104.), (104., 0., 96.)]);
        assert_eq!((first.size.height, first.line.top()), (114., 113.));
        let fifth = strip(200., &style(6, Placement::Top, 4));
        assert_eq!(at(&fifth), [(0., 37., 89.), (89., 37., 111.), (0., 0., 109.), (109., 0., 91.), (0., 74., 104.), (104., 74., 96.)]);
        let bottom = strip(320., &style(6, Placement::Bottom, 0));
        assert_eq!(at(&bottom)[2..4], [(203., 1., 117.), (0., 38., 104.)]);
        let at = |strip: &Strip| strip.tabs.iter().map(|tab| (tab.left(), tab.top(), tab.size.height)).collect::<Vec<_>>();
        let left = strip(130., &style(6, Placement::Left, 0));
        assert_eq!(at(&left), [(89., 0., 43.), (89., 43., 43.), (89., 86., 44.), (0., 0., 43.), (0., 43., 43.), (0., 86., 44.)]);
        assert_eq!(left.size.width, 181.);
        assert_eq!(at(&strip(130., &style(6, Placement::Right, 0)))[2..4], [(1., 86., 44.), (90., 0., 43.)]);
    }

    #[test]
    fn scrolled_to_the_selected_tab() {
        let mut style = Style { scrolls: true, ..style(6, Placement::Top, 0) };
        let sizes: Vec<_> = MANY.iter().map(|width| size(*width, 40.)).collect();
        let scrolled = Cell::new(0.);
        let first = Strip::new(&sizes, 320., &style, &scrolled);
        assert_eq!(first.hidden, Some((size(288., 40.), Bounds::new(point(288., 0.), size(32., 40.)))));
        assert_eq!(first.hidden_tabs(), [3, 4, 5]);
        style.selected = 5;
        let last = Strip::new(&sizes, 320., &style, &scrolled);
        assert_eq!((last.tabs[0].left(), last.tabs[5].left(), last.hidden_tabs()), (-194., 213., vec![0, 1, 2]));
        style.selected = 3;
        assert_eq!(Strip::new(&sizes, 320., &style, &scrolled).tabs[3].left(), 55.);
        style.selected = 0;
        assert_eq!(Strip::new(&sizes, 320., &style, &scrolled).tabs[0].left(), 0.);
        assert_eq!(Strip::new(&sizes, 500., &style, &scrolled).hidden, None);
    }

    /// Where each key goes from each tab, as in the reference build.
    #[test]
    fn keys_go_where_swing_goes() {
        let go = |key: &str, room: f32, placement: Placement, off: Option<usize>| -> Vec<usize> {
            (0..6)
                .map(|selected| {
                    let mut style = style(6, placement, selected);
                    if let Some(off) = off {
                        Rc::make_mut(&mut style.tabs)[off].enabled = false;
                    }
                    target(key, &strip(room, &style), &style).unwrap_or(selected)
                })
                .collect()
        };
        use Placement::{Bottom, Left, Right, Top};
        assert_eq!(go("left", 600., Top, None), [5, 0, 1, 2, 3, 4]);
        assert_eq!(go("right", 600., Top, Some(2)), [1, 3, 3, 4, 5, 0]);
        assert_eq!(go("up", 600., Top, None), [0, 1, 2, 3, 4, 5]);
        assert_eq!(go("up", 200., Top, None), [2, 3, 4, 5, 0, 1]);
        assert_eq!(go("down", 200., Top, None), [4, 5, 0, 1, 2, 3]);
        assert_eq!(go("up", 200., Top, Some(3)), [2, 4, 4, 5, 0, 1]);
        assert_eq!(go("down", 200., Top, Some(3)), [4, 5, 0, 1, 2, 4]);
        assert_eq!(go("up", 440., Top, None), [2, 4, 0, 0, 1, 1]);
        assert_eq!(go("down", 440., Bottom, None), [2, 4, 0, 0, 1, 1]);
        assert_eq!(go("pagedown", 440., Top, None), [1, 0, 3, 4, 5, 2]);
        assert_eq!(go("up", 300., Left, None), [5, 0, 1, 2, 3, 4]);
        assert_eq!(go("left", 130., Left, None), [3, 4, 5, 0, 1, 2]);
        assert_eq!(go("down", 130., Right, None), [1, 2, 0, 4, 5, 3]);
        assert_eq!(go("right", 130., Right, None), [3, 4, 5, 0, 1, 2]);
    }

    /// Pages with two fields, one and none.
    struct Pages {
        selected: usize,
        fields: Vec<gpui::Entity<crate::text_field::TextField>>,
        tabs: FocusHandle,
    }

    impl gpui::Render for Pages {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let fields = match self.selected {
                0 => &self.fields[..2],
                1 => &self.fields[2..],
                _ => &[],
            };
            TabbedPane::new("pane", ["A", "B", "C"].map(Tab::new).into(), self.selected)
                .focus_handle(self.tabs.clone())
                .page(div().children(fields.iter().cloned()))
        }
    }

    #[gpui::test]
    fn a_page_hands_its_focus_to_the_next_one(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let window = cx.add_window(|_, cx| Pages {
            selected: 0,
            fields: (0..3).map(|_| cx.new(crate::text_field::TextField::new)).collect(),
            tabs: cx.focus_handle(),
        });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        let focus = |pages: &Pages, cx: &App| -> Vec<FocusHandle> {
            pages.fields.iter().map(|field| gpui::Focusable::focus_handle(field, cx)).chain([pages.tabs.clone()]).collect()
        };
        let mut show = |selected: usize, focused: Option<usize>| {
            window
                .update(&mut cx, |pages, window, cx| {
                    pages.selected = selected;
                    if let Some(focused) = focused {
                        window.focus(&focus(pages, cx)[focused], cx);
                    }
                    cx.notify();
                })
                .unwrap();
            for _ in 0..3 {
                cx.update(|window, cx| window.draw(cx).clear(cx));
                cx.run_until_parked();
            }
            window.update(&mut cx, |pages, window, cx| focus(pages, cx).iter().position(|handle| handle.is_focused(window))).unwrap()
        };
        assert_eq!(show(0, Some(1)), Some(1));
        assert_eq!(show(1, None), Some(2));
        assert_eq!(show(0, None), Some(0));
        // Without a component to take it, the tabs have it, and keep it on the next page.
        assert_eq!(show(2, None), Some(3));
        assert_eq!(show(1, None), Some(3));
    }
}
