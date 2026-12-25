// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBEditorTabsBorder.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/TabSideSplitter.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayoutStrategy.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorTabbedContainer.kt
// - platform/platform-impl/src/com/intellij/ide/actions/TabListAction.java

//! The row or column of a group's tabs, scrolled by the wheel or the thin bar over it, with its buttons: the tabs' actions, and
//! the list of the tabs that don't fit.

use gpui::{AnyElement, StatefulInteractiveElement as _};
use jolt_ui::list_popup::{CustomRow, ListEntry, ListItem, ListPopup, ListStyle, PopupWindow};
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::scrollbar::{ScrollRange, TabsScrollBar};
use jolt_ui::size_aware::with_allocation;

use super::tab_layout::{self, SingleRow};
use super::*;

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
    /// The row's or column's bounds in the window, and whether the tabs don't fit there.
    bounds: Bounds<Pixels>,
    overflows: bool,
    /// The popup with the hidden tabs.
    list: Option<PopupWindow>,
}

impl TabsActivity {
    /// `doSetSelected`: the pointer doesn't keep a tab that was just selected out of view.
    pub fn selected(&mut self) {
        self.inside = false;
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

impl TabButton {
    pub fn of(tab: &EditorTab, options: &TabOptions) -> Option<Self> {
        let button = Self { pinned: tab.pinned, dirty: tab.dirty(), closes: !tab.pinned && options.close != 2 };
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

    /// Its icon, which changes with the pointer over the button, a `group`.
    pub fn render(self, group: SharedString, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let size = px(16.);
        let dot = self.dirty.then(|| {
            let diameter = px(6.);
            // `CloseTab.BadgeDotProvider` centers the pin's badge at (0.7, 0.2).
            div()
                .absolute()
                .size(diameter)
                .rounded_full()
                .when(self.pinned, |dot| dot.left(size * 0.7 - diameter / 2.).top(size * 0.2 - diameter / 2.))
                .bg(theme.color_or("IconBadge.infoBackground", if theme.is_dark() { 0x548AF7 } else { 0x588CF3 }))
                .when(self.closes, |dot| dot.group_hover(group.clone(), |s| s.invisible()))
        });
        let cross = (self.closes && !self.dirty)
            .then(|| div().absolute().group_hover(group.clone(), |s| s.invisible()).child(icon(general::CLOSE_SMALL)));
        let hovered = self
            .closes
            .then(|| div().absolute().invisible().group_hover(group.clone(), |s| s.visible()).child(icon(general::CLOSE_SMALL_HOVERED)));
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

impl EditorArea {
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
        // `DiffEditorTabTitleProvider`: a comparison has its title.
        let path = match tab.is_diff() {
            true => name.to_owned(),
            false => crate::search_everywhere::user_home_relative(&self.root.join(&tab.path)),
        };
        let preview =
            tab.preview.then(|| ActionTexts::message("messages.LangBundle", "preview.editor.tab.tooltip.text", &[], cx)).flatten();
        let path = SharedString::from(preview.map_or(path.clone(), |preview| format!("{preview} {path}")));
        // `SimpleColoredComponent.findFragmentAt`: the icon with its gap, and all before the name's component. Not where little
        // more than the icon shows.
        let icon_width = TabGeometry::ICON_SIZE;
        let shows_icon = TabOptions::get(cx).icons && text_end - geometry.icon_x >= icon_width * 2.;
        let icon_end = geometry.icon_x + icon_width + editor_tabs::ICON_TEXT_GAP;
        let icon_text = icon_description(tab.icon, cx).filter(|_| shows_icon);
        jolt_ui::help_tooltip::HelpTooltip::by_place(move |place| {
            if button.as_ref().is_some_and(|button| button.contains(&place.x)) {
                return None;
            }
            Some(icon_text.clone().filter(|_| place.x < icon_end).unwrap_or_else(|| path.clone()))
        })
    }

    /// `JBTabsImpl.groupPinnedFirst` in each group.
    pub(super) fn keep_pinned_first(&mut self) {
        let sides: std::collections::BTreeSet<_> =
            self.tabs.iter().flat_map(|tab| std::iter::once(tab.side).chain(tab.mirrors.keys().copied())).collect();
        for side in sides {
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

    /// The labels of a group's tabs, with their tabs' places in the area's list.
    fn geometries(&self, side: usize, window: &Window, cx: &App) -> Vec<(usize, TabGeometry)> {
        let geometry = |index: usize| {
            let tab = &self.tabs[index];
            let kind = TabKind::Strip { preview: tab.preview, pinned: tab.pinned, dirty: tab.dirty() };
            (index, TabGeometry::new(&self.tab_title(index, cx), kind, window, cx))
        };
        (0..self.tabs.len()).filter(|&index| self.tabs[index].in_side(side)).map(geometry).collect()
    }

    /// How wide the column of tabs at a side is: as wide as the widest, up to a limit that the divider beside them sets.
    fn column_width(&self, side: usize, geometries: &[(usize, TabGeometry)]) -> Pixels {
        let limit = self.groups.tab_limits.get(&side).map_or(editor_tabs::SIDE_TABS_LIMIT, |limit| px(*limit));
        geometries.iter().map(|(_, tab)| tab.width).fold(px(0.), Pixels::max).min(limit)
    }

    /// The labels' layout in `size`, which leaves out the border on top of a column (`JBEditorTabsBorder.effectiveBorder`); it
    /// counts as in `JBTabsImpl`, from that border.
    fn single_row(geometries: &[(usize, TabGeometry)], size: gpui::Size<Pixels>, cx: &App) -> SingleRow {
        let (theme, options) = (cx.theme(), TabOptions::get(cx));
        let insets = ButtonInsets::new(&options, theme).insets;
        let vertical = options.vertical();
        let border = f32::from(editor_tabs::TOP_BORDER);
        let labels = geometries.iter().map(|(_, tab)| f32::from(if vertical { tab.height } else { tab.width })).collect();
        if vertical {
            let start = border + f32::from(editor_tabs::side_tabs_top_inset(theme));
            let actions = (insets.top.into(), insets.bottom.into());
            return SingleRow { vertical, room: f32::from(size.height) + border, start, actions, labels };
        }
        let start = editor_tabs::FIRST_TAB_OFFSET.into();
        SingleRow { vertical, room: size.width.into(), start, actions: (insets.left.into(), insets.right.into()), labels }
    }

    /// The tabs of a group: the labels, the buttons and the border lines of `JBEditorTabsBorder`.
    pub(super) fn render_tabs(&self, side: usize, window: &Window, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (theme, options) = (cx.theme(), TabOptions::get(cx));
        let active = window.is_window_active()
            && (self.groups.floating.contains_key(&side) || (side == self.side() && self.focus_handle.contains_focused(window, cx)));
        let geometries = self.geometries(side, window, cx);
        let border = editor_tabs::TOP_BORDER;
        let line = div().absolute().bg(editor_tabs::under_tabs_border_color(theme));
        let place = div().absolute().left_0().right_0().bottom_0();
        let tabs = div().id("editor-tabs").relative().flex_none();
        let (tabs, line, place) = if options.vertical() {
            let line = line.top_0().bottom_0().w(border);
            let line = if options.after() { line.left_0() } else { line.right_0() };
            (tabs.h_full().w(self.column_width(side, &geometries)), Some(line), place.top_0())
        } else {
            let below = options.after();
            let row_height = editor_tabs::row_height(theme);
            // Above the editor the row holds the top border too (`JBEditorTabsBorder.effectiveBorder`).
            let top = if below { px(0.) } else { border };
            // `JBEditorTabsBorder.paintBorder`: a line under the last row of labels, at the row height plus the first label's
            // y less the thickness, or on top of a row below the editor. It is left out over a banner, whose
            // editor has a border of its own, and over a find bar
            // (`EditorTabbedContainer.shouldPaintBottomBorder`, `shouldPaintEditorTabsBottomBorder`).
            let is_covered = self.selected(side).and_then(|index| self.tabs.get(index)).is_some_and(|tab| {
                let content = tab.mirrors.get(&side).filter(|_| tab.side != side).unwrap_or(&tab.content);
                self.has_banner(tab, cx) || matches!(content, TabContent::Editor(editor) if editor.read(cx).has_search_bar())
            });
            let line = (below || !is_covered).then(|| line.top(if below { px(0.) } else { row_height }).left_0().right_0().h(border));
            (tabs.h(top + row_height), line, place.top(top))
        };
        let owner = cx.weak_entity();
        let labels = with_allocation(move |bounds, window, cx| {
            let labels = owner.update(cx, |area, cx| area.render_labels(side, geometries, active, bounds, window, cx));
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
        let bar = bar.bar().clone();
        tabs.child(place.child(labels))
            .children(line)
            .child(track)
            // `addMouseMotionAwtListener`: a motion tells that the pointer is over the tabs.
            .on_mouse_move(cx.listener(move |area, _, _, _| {
                let activity = area.groups.activity.entry(side).or_default();
                if !activity.inside {
                    (activity.inside, activity.alarm) = (true, None);
                }
            }))
            .on_hover(cx.listener(move |area, over: &bool, _, cx| {
                TabsScrollBar::toggle(&bar, *over, cx);
                if !over {
                    let activity = area.groups.activity.entry(side).or_default();
                    activity.inside = false;
                    activity.set_recently_active(side, cx);
                }
            }))
    }

    /// How far the labels are scrolled now (`ScrollableSingleRowLayout.recomputeToLayout`): to the selected one, unless the
    /// pointer is over them or they were scrolled by hand a moment ago.
    fn scroll_tabs(&mut self, side: usize, row: &SingleRow, active: bool, cx: &mut Context<Self>) -> f32 {
        let selected = self.selected_label(side);
        let is_adjusting = self.groups.bars.get(&side).is_some_and(|bar| bar.bar().read(cx).is_adjusting());
        let handle = self.groups.scroll.entry(side).or_default().clone();
        let activity = self.groups.activity.entry(side).or_default();
        let current = -f32::from(if row.vertical { handle.offset().y } else { handle.offset().x });
        // `EditorTabs.checkActive`.
        if activity.active != active {
            (activity.active, activity.recent, activity.alarm) = (active, false, None);
        }
        // `updateTabsOffsetFromScrollBar`.
        if !is_adjusting && (current != activity.offset || activity.adjusting) {
            activity.set_recently_active(side, cx);
        }
        activity.adjusting = is_adjusting;
        let mut offset = current.clamp(0., row.most());
        if !activity.inside
            && !activity.recent
            && !is_adjusting
            && let Some(selected) = selected.filter(|&it| it < row.labels.len())
        {
            offset = row.scrolled_to(selected, offset);
        }
        activity.offset = offset;
        if offset != current {
            let along = px(-offset);
            handle.set_offset(if row.vertical { point(px(0.), along) } else { point(along, px(0.)) });
        }
        offset
    }

    /// The labels, as many as fit in `bounds`, and the buttons beside them.
    fn render_labels(
        &mut self,
        side: usize,
        geometries: Vec<(usize, TabGeometry)>,
        active: bool,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let options = TabOptions::get(cx);
        let vertical = options.vertical();
        let row = Self::single_row(&geometries, bounds.size, cx);
        let offset = self.scroll_tabs(side, &row, active, cx);
        let overflows = row.overflows();
        let activity = self.groups.activity.entry(side).or_default();
        (activity.bounds, activity.overflows) = (bounds, overflows);
        if let Some(bar) = self.groups.bars.get(&side) {
            let extent = px(row.extent());
            bar.bar().read(cx).range().set(ScrollRange { content: extent + px(row.most()), viewport: extent, offset: px(offset) });
        }
        self.tab_bounds.borrow_mut().retain(|(_, group), _| *group != side);
        let size = bounds.size;
        let border = editor_tabs::TOP_BORDER;
        let ButtonInsets { insets, right } = ButtonInsets::new(&options, cx.theme());
        // `Vertical.getLayoutRec`: a tab in a column that reaches the buttons by more than that ends before them.
        let buttons = if overflows { BUTTON_WIDTH * 2. } else { BUTTON_WIDTH };
        let button_top = size.height - BUTTON_HEIGHT - insets.bottom;
        let labels: Vec<_> = row
            .places(offset)
            .into_iter()
            .zip(geometries)
            .filter_map(|(place, (index, tab))| {
                let place = place?;
                let (start, end) = (px(place.start), px(place.end));
                let given = if vertical {
                    let shared = (end - border).min(button_top + BUTTON_HEIGHT) - (start - border).max(button_top);
                    Some(if shared > tab.height * 0.4 { size.width - right - buttons - insets.left } else { size.width })
                } else {
                    (end - start < tab.width).then_some(end - start)
                };
                Some(self.render_tab(index, side, tab, given, (-start).max(px(0.)), active, window, cx))
            })
            .collect();
        let handle = self.groups.scroll.entry(side).or_default();
        let strip = div().id("editor-tab-labels").absolute().top_0().left_0().track_scroll(handle);
        let content = div().flex_none().flex().gap(-border).children(labels);
        let strip = if vertical {
            let content = content.flex_col().items_start().w_full().h(size.height + px(row.most())).pt(px(row.start) - border);
            strip.right_0().bottom_0().overflow_y_scroll().child(content)
        } else {
            // `layoutLabels`: they are cut off where the buttons start.
            let content = content.h_full().w(px(row.end() + row.most())).pl(px(row.start));
            strip.bottom_0().w(px(row.end())).overflow_x_scroll().child(content)
        };
        // `getEntryPointRect`, `getMoreRect`.
        let centered = ((size.height - BUTTON_HEIGHT) / 2.).floor();
        let button = |right: Pixels| {
            let button = div().absolute().right(right);
            if vertical { button.bottom(insets.bottom) } else { button.top(centered) }
        };
        div()
            .relative()
            .size_full()
            .child(strip)
            .children(overflows.then(|| button(right + BUTTON_WIDTH).child(self.list_button(side, cx))))
            .child(button(right).child(self.entry_point(side, cx)))
            .into_any_element()
    }

    /// The place of the selected tab among the group's.
    fn selected_label(&self, side: usize) -> Option<usize> {
        self.selected(side).map(|i| self.tabs[..i].iter().filter(|t| t.in_side(side)).count())
    }

    /// The button with the tabs' actions (`JBTabsImpl.entryPointToolbar`).
    fn entry_point(&self, side: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        ActionButton::new("editor-tabs-entry-point", general::MORE_VERTICAL).action("EditorTabsEntryPoint", None).on_click(cx.listener(
            move |this, event: &ClickEvent, window, cx| {
                if let Some(index) = this.selected(side) {
                    this.choose_side(index, side);
                    this.tab_popup(index, event.position(), window, cx);
                }
            },
        ))
    }

    /// The button that lists the tabs out of view (`JBTabsImpl.moreToolbar`, `TabListAction`).
    fn list_button(&self, side: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        ActionButton::new("editor-tabs-list", general::CHEVRON_DOWN_LARGE)
            .action("TabList", None)
            .on_click(cx.listener(move |area, _, window, cx| area.show_hidden_tabs(side, None, window, cx)))
    }

    /// `canShowMorePopup`: whether the tabs of a group don't fit.
    pub(super) fn hides_tabs(&self, side: usize, cx: &App) -> bool {
        !TabOptions::get(cx).hidden() && self.groups.activity.get(&side).is_some_and(|activity| activity.overflows)
    }

    /// `JBTabsImpl.showListPopup`: the tabs out of view, those after the ones in view under a line; `at` selects a row.
    pub(super) fn show_hidden_tabs(&mut self, side: usize, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let geometries = self.geometries(side, window, cx);
        let (bounds, active) = self.groups.activity.get(&side).map(|activity| (activity.bounds, activity.active)).unwrap_or_default();
        let row = Self::single_row(&geometries, bounds.size, cx);
        if TabOptions::get(cx).hidden() || !row.overflows() {
            return;
        }
        let offset = self.scroll_tabs(side, &row, active, cx);
        let places = row.places(offset);
        let hidden: Vec<_> = (0..geometries.len()).filter(|&label| row.is_hidden(label, places[label].as_ref())).collect();
        if hidden.is_empty() {
            return;
        }
        let after = hidden.iter().position(|&label| places[label].as_ref().is_none_or(|place| place.start >= 0.));
        let mut entries = vec![];
        for (position, &label) in hidden.iter().enumerate() {
            if position > 0 && after == Some(position) {
                entries.push(ListEntry::Separator);
            }
            entries.push(self.hidden_tab_row(geometries[label].0, side, position, window, cx));
        }
        // `HIDDEN_INFOS_SELECT_INDEX_KEY`.
        let initial_index = at.map(|at| at.min(hidden.len() - 1));
        let popup = cx.new(|cx| ListPopup::new(None, entries, cx).with_style(ListStyle { initial_index, ..Default::default() }));
        // `getMoreRect`: the popup's corner is the button's bottom left one.
        let insets = ButtonInsets::new(&TabOptions::get(cx), cx.theme());
        let origin = if row.vertical {
            point(bounds.right() - insets.right - BUTTON_WIDTH * 2., bounds.bottom() - insets.insets.bottom)
        } else {
            point(bounds.right() - insets.insets.right - BUTTON_WIDTH * 2., bounds.bottom())
        };
        let (owner, main) = (cx.weak_entity(), window.window_handle());
        let chosen = move |id: Option<SharedString>, cx: &mut App| {
            let Some(path) = id else { return };
            let _ = main.update(cx, |_, window, cx| {
                owner.update(cx, |area, cx| {
                    if let Some(index) = area.tab_at(side, &path) {
                        area.choose_side(index, side);
                        area.activate(index, window, cx);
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
        let button = if options.close != 2 || tab.pinned || tab.dirty() { icon_size } else { px(0.) };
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
        // `BoxLayout`: the name (`SimpleColoredComponent` without borders) in the middle.
        let component_top = f32::from(HEIGHT) as i32 / 2 - metrics.height / 2;
        let text_top = metrics.top_for_baseline(component_top + metrics.colored_component_baseline(metrics.height));
        let line_height = metrics.line_height();
        let button = TabButton::of(tab, &options);
        let path = SharedString::from(tab.path.to_string_lossy().into_owned());
        let (owner, main, id) = (cx.weak_entity(), window.window_handle(), path.clone());
        let (text, size) = (name.clone(), theme.ui_font_size);
        let render = move |_: bool, _: &mut Window, cx: &mut App| {
            let group = SharedString::from(format!("hidden-tab-button-{position}"));
            let (owner, id) = (owner.clone(), id.clone());
            let icon_top = (HEIGHT - icon_size) / 2.;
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
        let room = self.groups.panes.get(&side)?.get().width;
        if !options.vertical() || room <= px(0.) {
            return None;
        }
        let width = self.column_width(side, &self.geometries(side, window, cx));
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
