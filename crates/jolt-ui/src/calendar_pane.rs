// Copyright (c) 2005-2014, Michael Baranov. All rights reserved. Use of this source code is governed by the BSD 3-Clause license
// in crates/jolt-ui/microba/LICENSE.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community's libraries/microba:
// - src/com/michaelbaranov/microba/calendar/CalendarPane.java
// - src/com/michaelbaranov/microba/calendar/ui/basic/BasicCalendarPaneUI.java
// - src/com/michaelbaranov/microba/calendar/ui/basic/ClassicCalendarPanel.java
// - src/com/michaelbaranov/microba/calendar/ui/basic/CalendarHeader.java
// - src/com/michaelbaranov/microba/calendar/ui/basic/CalendarGridPanel.java
// - src/com/michaelbaranov/microba/calendar/ui/basic/AuxPanel.java
// - resources/com/michaelbaranov/microba/calendar/DefaultCalendarResources.properties

//! microba's `CalendarPane` in its classic style, as a date picker's popup shows it: buttons to go
//! a year or a month back and forth around the month's name, the weekdays' header, the month's
//! days in a grid, and the today and none buttons.

use std::sync::Arc;

use chrono::{Datelike, Months, NaiveDate, Weekday};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    RenderImage, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::button::Button;
use crate::focus_order::FocusOrder;
use crate::{ActiveTheme, FontMetrics};

const BACK_FAST: &[u8] = include_bytes!("../microba/back-fast-16.png");
const BACK: &[u8] = include_bytes!("../microba/back-16.png");
const FORWARD: &[u8] = include_bytes!("../microba/forward-16.png");
const FORWARD_FAST: &[u8] = include_bytes!("../microba/forward-fast-16.png");

/// The pane's border in the picker's popup (`setBorder(createEmptyBorder(1, 3, 0, 3))`).
pub const PANE_INSETS: (f32, f32, f32, f32) = (1., 3., 0., 3.);
/// The classic panel's insets under its cells (`Insets(0, 0, 3, 0)`), and the label's at its sides.
const CLASSIC_BOTTOM: f32 = 3.;
const LABEL_SIDE: f32 = 3.;
/// `setPreferredLabelSize`: the widest month name and 10.
const LABEL_EXTRA: f32 = 10.;
/// The header's and the grid's `GridLayout` gaps, the header's border at its sides, its labels'
/// border above and below, and the grid's border and its labels'.
const GRID_GAP: f32 = 2.;
const HEADER_SIDE: f32 = 1.;
const HEADER_LABEL_Y: f32 = 3.;
const GRID_BORDER: f32 = 1.;
const DAY_BORDER: f32 = 1.;
/// `CalendarResources.KEY_TODAY` and `KEY_NONE` in English.
const TODAY: &str = "today";
const NONE: &str = "none";

/// What the pane tells its picker.
pub enum CalendarEvent {
    /// A date chosen in the grid, by today or none (`PROPERTY_NAME_DATE`).
    Date(Option<NaiveDate>),
    /// The selected date clicked again (`fireActionEvent`).
    Action,
    /// Enter (`commitEdit`): the date to commit.
    Commit(Option<NaiveDate>),
    /// Escape (`revertEdit`).
    Revert,
}

pub struct CalendarPane {
    /// The selected date (`CalendarGridPanel.date`).
    date: Option<NaiveDate>,
    /// A day of the month shown (`baseDate`).
    base: NaiveDate,
    /// The day the keyboard is on (`focusDate`).
    focus_date: NaiveDate,
    /// The date was set to none (`explicitDateSetToNullFlag`).
    explicit_none: bool,
    /// The grid's focus.
    focus: FocusHandle,
    /// The arrows', and those of today and none.
    arrows: [FocusHandle; 4],
    aux: [FocusHandle; 2],
    /// The navigation icons and the scale they were made for.
    icons: Option<(f32, Option<[Arc<RenderImage>; 4]>)>,
    /// The year the month label was sized for (`setPreferredLabelSize` runs as the panel is made).
    label_year: i32,
}

impl EventEmitter<CalendarEvent> for CalendarPane {}

impl Focusable for CalendarPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// `getActualMaximum(DAY_OF_MONTH)`.
fn days_in_month(date: NaiveDate) -> u32 {
    let first = date.with_day(1).expect("a month has a first day");
    let next = first.checked_add_months(Months::new(1)).expect("in range");
    next.signed_duration_since(first).num_days() as u32
}

/// `getFocusDateForDate`: the date, or the month's first day.
fn focus_for(date: Option<NaiveDate>, base: NaiveDate) -> NaiveDate {
    date.unwrap_or_else(|| base.with_day(1).expect("a month has a first day"))
}

/// The first day of the week (`Calendar.getFirstDayOfWeek`) in the locale Jolt formats dates in.
const FIRST_DAY: Weekday = Weekday::Mon;

/// The days before the month's first in its first row (`skipBefore`).
fn skip_before(base: NaiveDate) -> u32 {
    let first = base.with_day(1).expect("a month has a first day");
    (first.weekday().num_days_from_monday() + 7 - FIRST_DAY.num_days_from_monday()) % 7
}

fn decode(png: &[u8], scale: f32) -> Option<Arc<RenderImage>> {
    let pixels = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.to_rgba8();
    Some(crate::date_picker::raster_image(&pixels, scale))
}

/// The navigation buttons' icons at `scale`.
fn icons(scale: f32) -> Option<[Arc<RenderImage>; 4]> {
    Some([decode(BACK_FAST, scale)?, decode(BACK, scale)?, decode(FORWARD, scale)?, decode(FORWARD_FAST, scale)?])
}

/// The sizes the pane lays out with, from its fonts.
struct Metrics {
    label_width: f32,
    font_height: f32,
    button: f32,
    small_button: f32,
    today_width: f32,
    none_width: f32,
}

impl Metrics {
    /// The sizes for the year shown, whose months the label is measured with.
    fn new(year: i32, window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let size = theme.ui_font_size;
        let regular = crate::fonts::ui_font(&theme.ui_font_family);
        let bold = gpui::Font { weight: FontWeight::SEMIBOLD, ..regular.clone() };
        let width = |text: &str, font: &gpui::Font| f32::from(crate::text_metrics::java_string_width(text, font, size, window));
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        // `setPreferredLabelSize`: each month of the year in the label's bold font.
        let label_width = (1..=12)
            .filter_map(|month| NaiveDate::from_ymd_opt(year, month, 1))
            .map(|date| width(&date.format("%B %Y").to_string(), &bold))
            .fold(0., f32::max)
            + LABEL_EXTRA;
        Self {
            label_width,
            font_height: metrics.height as f32,
            button: Button::width("", window, cx),
            // `nextButton.setPreferredSize(psz.height, psz.height)`: square.
            small_button: crate::form::field_height(cx),
            today_width: Button::width(&today_text(chrono::Local::now().date_naive()), window, cx),
            none_width: Button::width(NONE, window, cx),
        }
    }

    fn classic_width(&self) -> f32 {
        2. * self.button + 2. * self.small_button + 2. * LABEL_SIDE + self.label_width
    }

    fn classic_height(&self) -> f32 {
        self.small_button + CLASSIC_BOTTOM
    }

    fn header_height(&self) -> f32 {
        self.font_height + 2. * HEADER_LABEL_Y
    }

    fn day_height(&self) -> f32 {
        self.font_height + 2. * DAY_BORDER
    }

    fn grid_height(&self) -> f32 {
        6. * self.day_height() + 5. * GRID_GAP + 2. * GRID_BORDER
    }

    fn aux_height(&self) -> f32 {
        self.small_button
    }
}

/// `AuxPanel.reflectData`: "today: " and the date in the medium style.
fn today_text(today: NaiveDate) -> String {
    format!("{TODAY}: {}", today.format("%-d %b %Y"))
}

/// `GridLayout.layoutContainer` along one axis: the cells' size and where the first starts.
fn grid_cells(available: f32, count: i32, gap: f32) -> (f32, f32) {
    let available = available as i32;
    let gap = gap as i32;
    let cell = (available - (count - 1) * gap) / count;
    let extra = (available - (cell * count + (count - 1) * gap)) / 2;
    (cell as f32, extra as f32)
}

impl CalendarPane {
    pub fn new(date: Option<NaiveDate>, cx: &mut Context<Self>) -> Self {
        let base = date.unwrap_or_else(|| chrono::Local::now().date_naive());
        Self {
            date,
            base,
            focus_date: focus_for(date, base),
            explicit_none: date.is_none(),
            focus: cx.focus_handle(),
            arrows: std::array::from_fn(|_| cx.focus_handle()),
            aux: std::array::from_fn(|_| cx.focus_handle()),
            icons: None,
            label_year: base.year(),
        }
    }

    /// The pane's preferred size with its border (`GridBagLayout` of its rows), showing a month
    /// of `year`.
    pub fn preferred_size(year: i32, window: &Window, cx: &App) -> (f32, f32) {
        let m = Metrics::new(year, window, cx);
        let width = m.classic_width().max(m.today_width + m.none_width);
        let (top, left, bottom, right) = PANE_INSETS;
        (width + left + right, top + m.classic_height() + m.header_height() + m.grid_height() + m.aux_height() + bottom)
    }

    /// `CalendarPane.setDate` from the picker: the grid shows the date's month.
    pub fn set_date(&mut self, date: Option<NaiveDate>, cx: &mut Context<Self>) {
        self.date = date;
        self.base = date.unwrap_or_else(|| chrono::Local::now().date_naive());
        self.explicit_none = date.is_none();
        self.focus_date = focus_for(date, self.base);
        cx.notify();
    }

    /// `ClassicCalendarPanel`'s buttons and `addMonth`: the month shown moves (`setBaseDate`),
    /// the keyboard's day kept within it.
    fn add_months(&mut self, months: i32, cx: &mut Context<Self>) {
        let moved = if months >= 0 {
            self.base.checked_add_months(Months::new(months as u32))
        } else {
            self.base.checked_sub_months(Months::new(months.unsigned_abs()))
        };
        let Some(base) = moved else { return };
        self.base = base;
        let day = self.focus_date.day().min(days_in_month(base));
        self.focus_date = base.with_day(day).unwrap_or(base);
        cx.notify();
    }

    /// `CalendarGridPanel.setDate`.
    fn choose(&mut self, date: Option<NaiveDate>, cx: &mut Context<Self>) {
        let old = self.date;
        self.date = date;
        self.explicit_none = date.is_none();
        self.focus_date = focus_for(date, self.base);
        if old != date {
            cx.emit(CalendarEvent::Date(date));
        }
        cx.notify();
    }

    /// `getDateToCommit`: the keyboard's day, unless the date was set to none.
    fn date_to_commit(&self) -> Option<NaiveDate> {
        if self.explicit_none { self.date } else { Some(self.focus_date) }
    }

    /// The grid's cell `index` (0 to 41) as a day of the month shown.
    fn day_at(&self, index: u32) -> Option<NaiveDate> {
        let skip = skip_before(self.base);
        let day = index.checked_sub(skip)? + 1;
        (day <= days_in_month(self.base)).then(|| self.base.with_day(day)).flatten()
    }

    /// `getFocusedIndex`.
    fn focused_index(&self) -> u32 {
        skip_before(self.base) + self.focus_date.day().min(days_in_month(self.base)) - 1
    }

    /// The keys of the grid: `CalendarGridPanel.keyPressed`, whatever is held with an arrow, and its bindings.
    fn grid_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let index = self.focused_index() as i32;
        let (row, col) = (index / 7, index % 7);
        let target = match event.keystroke.key.as_str() {
            "down" if row < 5 => Some((row + 1) * 7 + col),
            "up" if row > 0 => Some((row - 1) * 7 + col),
            "left" if col > 0 => Some(row * 7 + col - 1),
            "right" if col < 6 => Some(row * 7 + col + 1),
            // The grid's "##microba.commit##": the keyboard's day becomes the date.
            "enter" | "space" if !event.keystroke.modifiers.modified() => {
                let day = self.focus_date;
                self.choose(Some(day), cx);
                cx.stop_propagation();
                return;
            }
            _ => None,
        };
        // `setFocusedByIndex`: only onto a day of the month.
        if let Some(day) = target.and_then(|target| self.day_at(target as u32)) {
            self.focus_date = day;
            self.explicit_none = false;
            cx.notify();
        }
        if target.is_some() || matches!(event.keystroke.key.as_str(), "down" | "up" | "left" | "right") {
            cx.stop_propagation();
        }
    }

    /// The pane's own bindings (`BasicCalendarPaneUI.installKeyboardActions`), whichever part of it has the focus, and Tab, which
    /// goes round inside of it (`setFocusCycleRoot`).
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        match event.keystroke.key.as_str() {
            "tab" if !modifiers.modified() || modifiers == gpui::Modifiers::shift() => {
                let parts = self.arrows.iter().chain([&self.focus]).chain(&self.aux);
                let order = parts.fold(FocusOrder::default(), |order, part| order.then(part.clone(), true));
                order.go(!modifiers.shift, window, cx);
                cx.notify();
            }
            _ if modifiers.modified() => return,
            "enter" => self.commit(cx),
            "escape" => cx.emit(CalendarEvent::Revert),
            "pageup" => self.add_months(1, cx),
            "pagedown" => self.add_months(-1, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        cx.emit(CalendarEvent::Commit(self.date_to_commit()));
    }
}

impl Render for CalendarPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = Metrics::new(self.label_year, window, cx);
        let theme = cx.theme();
        let size = theme.ui_font_size;
        let regular = crate::fonts::ui_font(&theme.ui_font_family);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        let panel = theme.color_or("Panel.background", 0x191A1C);
        let header_background = theme.color_or("activeCaption", 0x434E60);
        let header_foreground = theme.color_or("controlText", 0xBBBBBB);
        let grid_background = theme.color_or("TextField.background", 0x191A1C);
        let grid_foreground = theme.color_or("TextField.foreground", 0xD1D3D9);
        let selection = theme.color_or("ComboBox.selectionBackground", 0x2A4371);
        let focus_color = theme.color_opt("TabbedPane.focus").unwrap_or_else(|| system_focus_color(cx).into());
        let button_foreground = theme.color_or("Button.foreground", 0xD1D3D9);
        let focused = crate::popup_window::has_focus(&self.focus, window);
        let (_, left, _, right) = PANE_INSETS;
        let (pane_width, _) = Self::preferred_size(self.label_year, window, cx);
        let width = pane_width - left - right;
        // A label's text centered in `width` (`JLabel.CENTER`, halving as ints), on its baseline.
        let centered = |text: SharedString, font: &gpui::Font, width: f32, height: f32, color: gpui::Hsla, window: &Window| {
            let text_width = f32::from(crate::text_metrics::java_string_width(&text, font, size, window));
            let x = ((width as i32 - text_width as i32) / 2) as f32;
            let baseline = metrics.label_baseline(0, height as i32);
            div()
                .absolute()
                .left(px(x))
                .top(metrics.top_for_baseline(baseline))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .font(font.clone())
                .text_color(color)
                .child(text)
        };
        let bold = gpui::Font { weight: FontWeight::SEMIBOLD, ..regular.clone() };

        // `ClassicCalendarPanel`: the label's cell takes the room the buttons leave.
        let scale = window.scale_factor();
        if self.icons.as_ref().is_none_or(|(made, _)| *made != scale) {
            self.icons = Some((scale, icons(scale)));
        }
        let icons = self.icons.clone().and_then(|(_, icons)| icons);
        let view = cx.entity().downgrade();
        let nav = |id: &'static str, index: usize, months: i32, small: bool| {
            let view = view.clone();
            let button = Button::new(id, "")
                .image(icons.as_ref().map(|icons| icons[index].clone()))
                .focus_handle(self.arrows[index].clone())
                .on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| this.add_months(months, cx)).ok();
                });
            if small { button.fixed_width(m.small_button) } else { button }
        };
        let label_cell = width - 2. * m.button - 2. * m.small_button;
        let month = SharedString::from(self.base.format("%B %Y").to_string());
        let classic = div()
            .relative()
            .h(px(m.classic_height()))
            .bg(panel)
            .flex()
            .child(nav("calendar-back-fast", 0, -12, false))
            .child(nav("calendar-back", 1, -1, true))
            .child(div().relative().w(px(label_cell)).h(px(crate::form::field_height(cx))).child(
                div().absolute().left(px(LABEL_SIDE)).top(px(((crate::form::field_height(cx) - m.font_height) / 2.).floor())).child(
                    div().relative().w(px(label_cell - 2. * LABEL_SIDE)).h(px(m.font_height)).child(centered(
                        month,
                        &bold,
                        label_cell - 2. * LABEL_SIDE,
                        m.font_height,
                        header_foreground_for_label(theme),
                        window,
                    )),
                ),
            ))
            .child(nav("calendar-forward", 2, 1, true))
            .child(nav("calendar-forward-fast", 3, 12, false));

        // `CalendarHeader`: the weekdays' short names in bold.
        let (header_cell, header_x) = grid_cells(width - 2. * HEADER_SIDE, 7, GRID_GAP);
        let mut header = div().relative().h(px(m.header_height())).bg(header_background);
        for column in 0..7u32 {
            let weekday = (0..column).fold(FIRST_DAY, |day, _| day.succ());
            let name = SharedString::from(
                NaiveDate::from_isoywd_opt(2026, 1, weekday).map(|date| date.format("%a").to_string()).unwrap_or_default(),
            );
            let x = HEADER_SIDE + header_x + column as f32 * (header_cell + GRID_GAP);
            header = header.child(div().absolute().left(px(x)).top_0().w(px(header_cell)).h(px(m.header_height())).child(
                div().absolute().left_0().top(px(HEADER_LABEL_Y)).w(px(header_cell)).h(px(m.font_height)).child(centered(
                    name,
                    &bold,
                    header_cell,
                    m.font_height,
                    header_foreground,
                    window,
                )),
            ));
        }

        // `CalendarGridPanel`: the month's days, the selected one filled, the keyboard's framed
        // while the grid has the focus, which frames the grid too.
        let (cell_width, cell_x) = grid_cells(width - 2. * GRID_BORDER, 7, GRID_GAP);
        let (cell_height, cell_y) = grid_cells(m.grid_height() - 2. * GRID_BORDER, 6, GRID_GAP);
        let selected = self.date.filter(|date| date.year() == self.base.year() && date.month() == self.base.month());
        let focused_index = self.focused_index();
        let grid =
            div().relative().h(px(m.grid_height())).bg(grid_background).when(focused, |grid| grid.border_1().border_color(focus_color));
        let mut grid =
            grid.track_focus(&self.focus).on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.grid_key_down(event, cx)));
        for index in 0..42u32 {
            let Some(day) = self.day_at(index) else { continue };
            let (row, column) = (index / 7, index % 7);
            let x = GRID_BORDER + cell_x + column as f32 * (cell_width + GRID_GAP) - if focused { 1. } else { 0. };
            let y = GRID_BORDER + cell_y + row as f32 * (cell_height + GRID_GAP) - if focused { 1. } else { 0. };
            let is_selected = selected == Some(day);
            let is_focused = focused && index == focused_index;
            let view = view.clone();
            grid = grid.child(
                div()
                    .id(("calendar-day", index))
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(cell_width))
                    .h(px(cell_height))
                    .when(is_selected, |cell| cell.bg(selection))
                    .when(is_focused, |cell| cell.border_1().border_color(focus_color))
                    .child(
                        div()
                            .absolute()
                            .left(px(if is_focused { 0. } else { DAY_BORDER }))
                            .top(px(if is_focused { 0. } else { DAY_BORDER }))
                            .w(px(cell_width - 2. * DAY_BORDER))
                            .h(px(m.font_height))
                            .child(centered(
                                day.day().to_string().into(),
                                &regular,
                                cell_width - 2. * DAY_BORDER,
                                m.font_height,
                                grid_foreground,
                                window,
                            )),
                    )
                    // `mouseClicked`: the day becomes the date; the selected day clicked again
                    // closes the popup.
                    .on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            window.focus(&this.focus, cx);
                            let was_selected = this.date == Some(day);
                            this.choose(Some(day), cx);
                            if was_selected {
                                cx.emit(CalendarEvent::Action);
                            }
                        })
                        .ok();
                    }),
            );
        }

        // `AuxPanel`: borderless today and none buttons at the row's ends. They don't show that they have the focus.
        let link_button = |id: &'static str, focus: &FocusHandle, text: SharedString, button_width: f32, event: Option<NaiveDate>| {
            let view = view.clone();
            let text_width = f32::from(crate::text_metrics::java_string_width(&text, &regular, size, window));
            let body = button_width - 2. * crate::button::INSETS;
            let x = crate::button::INSETS + ((body as i32) / 2 - (text_width as i32) / 2) as f32;
            let baseline = metrics.label_baseline(crate::button::INSETS as i32, 28);
            crate::button::with_focus(div().id(id), focus.clone(), None)
                .relative()
                .flex_none()
                .w(px(button_width))
                .h(px(m.aux_height()))
                .child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(metrics.top_for_baseline(baseline))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .text_color(button_foreground)
                        .child(text),
                )
                .on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        // `gridPanel.setDate(date)` then `peer.commitEdit()`.
                        this.choose(event, cx);
                        this.commit(cx);
                    })
                    .ok();
                })
        };
        let today = chrono::Local::now().date_naive();
        // `GridBagLayout`: each cell (weight 1) gets half the room left, rounded down, and the
        // cells are centered; today sits at its cell's start, none at its cell's end.
        let extra = ((width - m.today_width - m.none_width) as i32 / 2).max(0) as f32;
        let used = m.today_width + m.none_width + 2. * extra;
        let origin = ((width - used) as i32 / 2) as f32;
        let aux = div()
            .relative()
            .h(px(m.aux_height()))
            .bg(panel)
            .child(div().absolute().left(px(origin)).top_0().child(link_button(
                "calendar-today",
                &self.aux[0],
                today_text(today).into(),
                m.today_width,
                Some(today),
            )))
            .child(div().absolute().left(px(origin + used - m.none_width)).top_0().child(link_button(
                "calendar-none",
                &self.aux[1],
                NONE.into(),
                m.none_width,
                None,
            )));

        let (top, left, _, _) = PANE_INSETS;
        div()
            .id("calendar-pane")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.key_down(event, window, cx)))
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .font(regular.clone())
            .text_size(size)
            .pt(px(top))
            .pl(px(left))
            .w(px(pane_width))
            .child(div().w(px(width)).flex().flex_col().child(classic).child(header).child(grid).child(aux))
    }
}

/// `TabbedPane.focus`, which the Islands themes leave to the look they are based on (`createBaseLaF`): on macOS the system's color
/// of texts, which goes by its appearance rather than by the theme, elsewhere that of Swing's own look (`OceanTheme`'s first
/// primary color).
fn system_focus_color(cx: &App) -> gpui::Rgba {
    use gpui::WindowAppearance::{Dark, VibrantDark};
    match cx.window_appearance() {
        _ if !cfg!(target_os = "macos") => gpui::rgb(0x6382BF),
        Dark | VibrantDark => gpui::rgba(0xFFFFFFD8),
        _ => gpui::rgba(0x000000D8),
    }
}

/// The month's label keeps the label's foreground (`JLabel`).
fn header_foreground_for_label(theme: &crate::Theme) -> gpui::Hsla {
    theme.color_or("Label.foreground", 0xD1D3D9)
}

use gpui::prelude::FluentBuilder as _;

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext};
    use std::{cell::RefCell, rc::Rc};

    type Events = Rc<RefCell<Vec<String>>>;

    fn calendar(cx: &mut TestAppContext) -> (Entity<CalendarPane>, Events, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Light", cx).expect("the theme"));
        let (pane, mut cx) = cx.add_window_view(|_, cx| CalendarPane::new(NaiveDate::from_ymd_opt(2026, 12, 16), cx));
        let events = Events::default();
        let told = events.clone();
        cx.update(|window, cx| {
            window.activate_window();
            window.focus(&pane.focus_handle(cx), cx);
            let listener = cx.subscribe(&pane, move |_, event: &CalendarEvent, _| {
                let day = |day: &Option<NaiveDate>| day.map_or("none".into(), |day| day.format("%m-%d").to_string());
                told.borrow_mut().push(match event {
                    CalendarEvent::Date(date) => format!("date {}", day(date)),
                    CalendarEvent::Commit(date) => format!("commit {}", day(date)),
                    CalendarEvent::Action => "action".into(),
                    CalendarEvent::Revert => "revert".into(),
                });
            });
            listener.detach();
        });
        cx.run_until_parked_with_frame();
        (pane, events, cx)
    }

    fn keys(keys: &'static str, cx: &mut VisualTestContext) {
        for key in keys.split(' ') {
            cx.simulate_keystrokes(key);
            cx.simulate_event(KeyUpEvent { keystroke: Keystroke::parse(key).expect("a key") });
            cx.run_until_parked_with_frame();
        }
    }

    #[gpui::test]
    fn tab_goes_round_the_parts_which_have_their_own_keys(cx: &mut TestAppContext) {
        let (pane, events, mut cx) = calendar(cx);
        let cx = &mut cx;
        let month = |cx: &VisualTestContext| pane.read_with(cx, |pane, _| pane.base.format("%Y-%m").to_string());
        // From the days to today, none and the first arrow.
        keys("tab tab tab space", cx);
        assert_eq!(month(cx), "2025-12");
        keys("tab space tab space tab space", cx);
        assert_eq!(month(cx), "2026-12", "a month back, one on, and a year on");
        // An arrow key does nothing there, and the page keys work everywhere.
        keys("down left pageup", cx);
        assert_eq!((month(cx).as_str(), pane.read_with(cx, |pane, _| pane.focus_date.day())), ("2027-01", 16));
        assert!(events.borrow().is_empty());
        keys("tab pagedown right space", cx);
        assert_eq!(events.take(), ["date 12-17"]);
        // The day chosen already is no change.
        keys("enter", cx);
        assert!(events.borrow().is_empty());
        keys("shift-tab enter", cx);
        assert_eq!(events.take(), ["commit 12-17"]);
        keys("tab tab tab space", cx);
        assert_eq!(events.take(), ["date none", "commit none"]);
        keys("escape", cx);
        assert_eq!(events.take(), ["revert"]);
    }
}
