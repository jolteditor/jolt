//! What is wrong with the connection to a server, over its line in the list. Jolt's own.

use gpui::{
    App, AppContext as _, Bounds, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
    size,
};
use jolt_ui::button::{self, Button};
use jolt_ui::component_popup::ComponentPopup;
use jolt_ui::current_theme::{popup, window as window_theme};
use jolt_ui::fonts::small_font_size;
use jolt_ui::{ActiveTheme as _, icon, popup_window};
use jolt_util::machine_path::Machine;

use crate::project_sidebar::machine_name;
use crate::workers::servers::{self, Problem, Standing};
use crate::{connect_dialog, projects_window, workers};

const WIDTH: f32 = 440.;
/// `IntelliJSpacingConfiguration.horizontalDefaultGap` around the content.
const PADDING: f32 = 16.;
/// Two of its `verticalComponentGap`.
const GAP: f32 = 12.;
const BUTTON_GAP: f32 = 8.;
/// How many lines of what `ssh` said show without scrolling.
const LINES: usize = 6;
const LINE: f32 = 18.;

struct ConnectionPopup {
    machine: Machine,
    problem: Problem,
    complaint: Option<SharedString>,
    tried: SharedString,
    try_again: FocusHandle,
    edit: FocusHandle,
}

struct Closed;

impl EventEmitter<Closed> for ConnectionPopup {}

impl Focusable for ConnectionPopup {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.try_again.clone()
    }
}

/// Shows why Jolt can't connect to a server, at `place` in the window or in the middle of it.
pub(crate) fn show(machine: &Machine, place: Option<Point<Pixels>>, window: &mut Window, cx: &mut App) {
    let (Machine::Server(name), Standing::Refused { failure, at }) = (machine, Standing::of(machine, cx)) else { return };
    let time = crate::no_project::time_of_day(at);
    let content = cx.new(|cx| ConnectionPopup {
        machine: machine.clone(),
        problem: Problem::of(&failure, &servers::find(name)),
        complaint: servers::complaint(&failure).filter(|complaint| !complaint.is_empty()),
        tried: format!("Last tried at {time}").into(),
        try_again: cx.focus_handle().tab_stop(true),
        edit: cx.focus_handle().tab_stop(true),
    });
    let border = popup_window::default_content_border(cx);
    let inset = 2. * popup_window::border_inset(border);
    let size = size(WIDTH + inset, content.read(cx).height(cx) + inset);
    let origin = match place {
        Some(place) => popup_window::shown_at(window.bounds().origin + place, border),
        None => popup_window::centered(window.bounds(), size, cx),
    };
    let popup = ComponentPopup {
        bounds: Bounds::new(popup_window::fitted(origin, size, window, cx), size.map(px)),
        stays_when_inactive: false,
        dismissed: || Closed,
        closes: |_: &Closed| true,
    };
    jolt_ui::component_popup::show(content, popup, window, cx);
}

impl ConnectionPopup {
    fn lines(&self) -> usize {
        // Long lines are wrapped, by about this many characters.
        const LONG: usize = 60;
        self.complaint.as_ref().map_or(0, |text| text.lines().map(|line| line.chars().count().div_ceil(LONG).max(1)).sum()).min(LINES)
    }

    fn height(&self, cx: &App) -> f32 {
        let text_lines = self.problem.text.chars().count().div_ceil(64) as f32;
        let complaint = if self.complaint.is_some() { self.lines() as f32 * LINE + 2. * BUTTON_GAP + GAP } else { 0. };
        PADDING + LINE + GAP + text_lines * LINE + GAP + complaint + button::height(cx) - 2. * button::INSETS + PADDING
    }

    fn try_again(&mut self, cx: &mut Context<Self>) {
        let machine = self.machine.clone();
        cx.defer(move |cx| workers::connect(&machine, cx));
        cx.emit(Closed);
    }

    fn edit(&mut self, cx: &mut Context<Self>) {
        let name = machine_name(&self.machine);
        cx.emit(Closed);
        cx.defer(move |cx| projects_window::with_window(cx, move |_, window, cx| connect_dialog::edit(&name, window, cx)));
    }

    fn key_pressed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(Closed),
            "tab" if modifiers.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            "left" | "right" => {
                let other = if self.try_again.is_focused(window) { &self.edit } else { &self.try_again };
                window.focus(other, cx);
            }
            "enter" if self.edit.is_focused(window) => self.edit(cx),
            "enter" => self.try_again(cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for ConnectionPopup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let try_again = Button::new("try-again", "Try Again").default_button(true).focus_handle(self.try_again.clone());
        let try_again = try_again.on_click(cx.listener(|this, _, _, cx| this.try_again(cx)));
        let edit = Button::new("edit", "Edit Connection\u{2026}").focus_handle(self.edit.clone());
        let edit = edit.on_click(cx.listener(|this, _, _, cx| this.edit(cx)));
        let theme = cx.theme();
        let (small, muted) = (small_font_size(theme.ui_font_size), window_theme::info_foreground(theme));
        let title = div().flex().items_center().gap(px(BUTTON_GAP)).child(icon("expui/status/error.svg").size(px(16.)));
        let title = title.child(div().font_weight(FontWeight::BOLD).child(format!("Cannot connect to {}", machine_name(&self.machine))));
        let complaint = self.complaint.clone().map(|text| {
            div()
                .id("complaint")
                .h(px(self.lines() as f32 * LINE + 2. * BUTTON_GAP))
                .p(px(BUTTON_GAP))
                .overflow_y_scroll()
                .rounded(px(4.))
                .bg(theme.color_or("EditorPane.background", 0x1E1F22))
                .font(theme.editor_font())
                .text_size(small)
                .child(text)
        });
        let buttons = div().m(px(-button::INSETS)).flex().items_center().gap(px(BUTTON_GAP - 2. * button::INSETS));
        let tried = div().flex_1().flex().justify_end().text_size(small).text_color(muted).child(self.tried.clone());
        let content = div()
            .size_full()
            .p(px(PADDING))
            .flex()
            .flex_col()
            .gap(px(GAP))
            .line_height(px(LINE))
            .bg(popup::background(theme))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(window_theme::foreground(theme))
            .capture_key_down(cx.listener(Self::key_pressed))
            .child(title)
            .child(self.problem.text.clone())
            .children(complaint)
            .child(buttons.child(try_again).child(edit).child(tried));
        popup_window::bordered(popup_window::default_content_border(cx), content)
    }
}
