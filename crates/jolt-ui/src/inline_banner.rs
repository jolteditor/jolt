// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/InlineBanner.kt
// - platform/platform-api/src/com/intellij/ui/InlineBannerBase.kt
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.InlineBanner)

//! A message among other components, such as in a dialog or a tool window (`InlineBanner`): a round box in its status's
//! colors with an icon, a text that wraps, buttons at its top right and actions under the text. Links that don't fit go into
//! a menu, "More".

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Hsla, IntoElement, ParentElement, Pixels, Point, RenderOnce, SharedString, Styled, Task, Window, canvas, div,
    point, px,
};

use crate::action_button::ActionButton;
use crate::button::Button;
use crate::editor_notification_panel::Status;
use crate::html::{self, HtmlStyle};
use crate::java2d::{self, Paint, Stroke, StrokeControl};
use crate::link_label::LinkLabel;
use crate::list_popup::ListEntry;
use crate::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuItem};
use crate::selectable_text::{Selectable, SelectableKind};
use crate::text_metrics::{TEXT_PANE_CARET_WIDTH, centered};
use crate::wrapped_text::{self, Run, WrappedText};
use crate::{ActiveTheme as _, icon};

/// `InlineBannerBase.MINIMUM_WIDTH`.
pub const MINIMUM_WIDTH: f32 = 256.;
/// Its border.
const INSET: f32 = 12.;
/// Between the icon and the text, and the text and the actions.
const GAP: f32 = 8.;
const ICON: f32 = 16.;
const ARC: f32 = 16.;
/// The buttons at the top right (`createInplaceButton`), as far from the banner's corner, and from each other; and the room
/// that each takes from the text (`updateButtonsSize`), which is as high as that at least.
const BUTTON: f32 = 26.;
const BUTTON_INSET: f32 = 7.;
const BUTTON_GAP: f32 = 2.;
const BUTTON_ROOM: (f32, f32) = (22., 16.);
/// `HorizontalLayout` of the actions.
const ACTIONS_GAP: f32 = 16.;
/// With more links than this, only the first two show beside "More" (`DropDownActionLayout`).
const MOST_LINKS: usize = 3;
const LINKS_BESIDE_MORE: usize = 2;
/// How long a clicked button looks pressed (`myTimer`).
const CLICKED: Duration = Duration::from_millis(300);
/// The menu of a link, from its left and under it (`DropDownAction`).
const MENU_SHIFT: (f32, f32) = (-10., 2.);

/// What a button or a link does.
pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

struct BannerAction {
    text: SharedString,
    is_button: bool,
    run: Action,
}

struct Menu {
    tooltip: SharedString,
    entries: Vec<ListEntry>,
    choose: Rc<dyn Fn(SharedString, &mut Window, &mut App)>,
}

#[derive(IntoElement)]
pub struct InlineBanner {
    id: SharedString,
    status: Status,
    message: SharedString,
    width: f32,
    /// None for the status's.
    icon: Option<Option<SharedString>>,
    closes: bool,
    on_close: Option<Action>,
    gear: Option<(SharedString, Action)>,
    menu: Option<Menu>,
    actions: Vec<BannerAction>,
}

/// The menu that shows, and the button that was clicked just now.
#[derive(Default)]
struct State {
    menu: ContextMenu,
    clicked: Option<(&'static str, Task<()>)>,
}

impl State {
    fn click(&mut self, button: &'static str, cx: &mut Context<Self>) {
        let after = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CLICKED).await;
            this.update(cx, |this, cx| {
                this.clicked = None;
                cx.notify();
            })
            .ok();
        });
        self.clicked = Some((button, after));
        cx.notify();
    }
}

impl InlineBanner {
    /// A banner as wide as `width`, but [`MINIMUM_WIDTH`] at least. The message is HTML, whose links open in the browser.
    pub fn new(id: impl Into<SharedString>, status: Status, message: impl Into<SharedString>, width: f32) -> Self {
        Self {
            id: id.into(),
            status,
            message: message.into(),
            width: width.max(MINIMUM_WIDTH),
            icon: None,
            closes: true,
            on_close: None,
            gear: None,
            menu: None,
            actions: Vec::new(),
        }
    }

    /// Another icon than the status's, or none.
    pub fn icon(mut self, path: Option<SharedString>) -> Self {
        self.icon = Some(path);
        self
    }

    /// What the close button does. Its owner takes the banner away.
    pub fn on_close(mut self, close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(close));
        self
    }

    pub fn without_close_button(mut self) -> Self {
        self.closes = false;
        self
    }

    /// A link under the text.
    pub fn link(self, text: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.action(text.into(), false, Rc::new(run))
    }

    /// A button there.
    pub fn button(self, text: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.action(text.into(), true, Rc::new(run))
    }

    fn action(mut self, text: SharedString, is_button: bool, run: Action) -> Self {
        self.actions.push(BannerAction { text, is_button, run });
        self
    }

    /// A button with a gear at the top right (`setGearAction`).
    pub fn gear(mut self, tooltip: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.gear = Some((tooltip.into(), Rc::new(run)));
        self
    }

    /// A button with dots there that opens a list, `choose` getting the id of what is chosen (`setMenu`).
    pub fn menu(
        mut self,
        tooltip: impl Into<SharedString>,
        entries: Vec<ListEntry>,
        choose: impl Fn(SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.menu = Some(Menu { tooltip: tooltip.into(), entries, choose: Rc::new(choose) });
        self
    }

    /// The message's runs and links.
    fn runs(&self, cx: &App) -> (Vec<Run>, Vec<Option<SharedString>>) {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let style = HtmlStyle {
            font: font.clone(),
            bold: font.bold(),
            color: crate::current_theme::window::foreground(theme),
            link: theme.color_or("Link.activeForeground", 0x548AF7),
        };
        html::runs(&self.message, &style).into_iter().map(|part| (part.run, part.link)).unzip()
    }
}

/// Which actions show in `room` of those as wide as `actions` says, each with whether it is a button, and whether "More" does
/// (`DropDownActionLayout.layoutContainer`): links go into it from the last on, buttons never.
fn arrange(actions: &[(bool, f32)], more: f32, room: f32) -> (Vec<bool>, bool) {
    let links: Vec<usize> = (0..actions.len()).filter(|&index| !actions[index].0).collect();
    let mut shown = vec![true; actions.len()];
    let mut has_more = links.len() > MOST_LINKS;
    let mut count = if has_more { LINKS_BESIDE_MORE } else { links.len() };
    for &index in &links[count..] {
        shown[index] = false;
    }
    let width = |shown: &[bool], has_more: bool| {
        let widths = actions.iter().zip(shown).filter(|(_, shown)| **shown).map(|((_, width), _)| *width);
        widths.chain(has_more.then_some(more)).reduce(|sum, width| sum + ACTIONS_GAP + width).unwrap_or(0.)
    };
    while count > 0 && width(&shown, has_more) > room {
        has_more = true;
        count -= 1;
        shown[links[count]] = false;
    }
    (shown, has_more)
}

/// Measures the element it is in.
fn measured(bounds: &Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement + use<> {
    let bounds = bounds.clone();
    canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().left_0().top_0().size_full()
}

/// Where the menu of a "More" link shows (`DropDownAction`, `NotificationsManagerImpl.showPopup`).
pub(crate) fn more_menu_place(link: Bounds<Pixels>) -> Point<Pixels> {
    point(link.left() + px(MENU_SHIFT.0), link.bottom() + px(MENU_SHIFT.1))
}

/// The box (`InlineBannerBase.fillBanner`).
fn banner_box(background: Hsla, border: Hsla) -> impl IntoElement {
    let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let area = bounds.map(f32::from);
        let (x, y, width, height) = (area.origin.x, area.origin.y, area.size.width, area.size.height);
        let normalize = StrokeControl::Normalize;
        let fill = java2d::round_rectangle(x, y, width, height, ARC, ARC);
        java2d::paint_path(&fill, Paint { fill: Some(background), stroke: None, normalize }, bounds, window, cx);
        let line = java2d::round_rectangle(x, y, width - 1., height - 1., ARC, ARC);
        java2d::paint_path(&line, Paint { fill: None, stroke: Some(Stroke::new(border, 1.)), normalize }, bounds, window, cx);
    };
    canvas(|_, _, _| {}, paint).absolute().size_full()
}

impl RenderOnce for InlineBanner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(SharedString::from(format!("{}-state", self.id)), cx, |_, _| State::default());
        let (runs, links) = self.runs(cx);
        let theme = cx.theme();
        let size = theme.ui_font_size;
        let look = self.status.look(theme);
        let hover = theme.color_or("InlineBanner.hoverBackground", if theme.is_dark() { 0x393B40 } else { 0xEBECF0 });
        let pressed = theme.color_or("InlineBanner.pressedBackground", if theme.is_dark() { 0x43454A } else { 0xDFE1E5 });
        let radius = crate::current_theme::button_radius(theme);
        let button_colors = (
            gpui::transparent_black(),
            theme.color_opt("Notification.Button.borderColor").unwrap_or_else(|| theme.color_or("Button.startBorderColor", 0x4E5157)),
            theme.color_or("Button.foreground", if theme.is_dark() { 0xDFE1E5 } else { 0x000000 }),
        );
        let link_color = theme.color_or("Link.activeForeground", 0x548AF7);

        // `BorderLayout`: the icon, and the rest with the text over the actions.
        let icon_path = self.icon.clone().unwrap_or(look.icon.map(SharedString::from));
        let left = INSET + if icon_path.is_some() { ICON + GAP } else { 0. };
        let room = self.width - left - INSET;
        let buttons = [self.closes, self.gear.is_some(), self.menu.is_some()].iter().filter(|shown| **shown).count();
        let text_width = room - buttons as f32 * BUTTON_ROOM.0 - TEXT_PANE_CARET_WIDTH;
        let text_height = wrapped_text::height(&wrapped_text::layout(&runs, text_width, size, false, window, cx));
        let text_height = text_height.max(BUTTON_ROOM.1);
        let open = Rc::new(|url: &SharedString, _: &mut Window, cx: &mut App| cx.open_url(url));
        let text = WrappedText::new(runs, text_width, size).links(links, open);
        let text = text.selectable(Selectable::new(SharedString::from(format!("{}-text", self.id)), SelectableKind::EditorPane));

        let mut banner = div().relative().flex_none().w(px(self.width)).text_size(size).child(banner_box(look.background, look.border));
        if let Some(path) = icon_path {
            banner = banner.child(div().absolute().left(px(INSET)).top(px(INSET)).child(icon(path)));
        }
        banner = banner.child(div().absolute().left(px(left)).top(px(INSET)).child(text));

        let more_text = crate::notification_balloon::more_text(cx);
        let sizes: Vec<(f32, f32)> = self
            .actions
            .iter()
            .map(|action| match action.is_button {
                true => (Button::width(&action.text, window, cx), crate::button::height(cx)),
                false => LinkLabel::size(&action.text, false, window, cx),
            })
            .collect();
        let more_size = LinkLabel::size(&more_text, true, window, cx);
        let widths: Vec<(bool, f32)> = self.actions.iter().zip(&sizes).map(|(action, size)| (action.is_button, size.0)).collect();
        let (shown, has_more) = arrange(&widths, more_size.0, room);
        let mut height = INSET + text_height;
        if !self.actions.is_empty() {
            let top = height + GAP;
            let heights = sizes.iter().zip(&shown).filter(|(_, shown)| **shown).map(|((_, height), _)| *height);
            let row = heights.chain(has_more.then_some(more_size.1)).fold(0., f32::max);
            let mut x = left;
            let place = |x: f32, height: f32| div().absolute().left(px(x)).top(px(top + centered(row, height)));
            let mut hidden = Vec::new();
            for (index, (action, (width, height))) in self.actions.into_iter().zip(sizes).enumerate() {
                if !shown[index] {
                    hidden.push(action);
                    continue;
                }
                let id = SharedString::from(format!("{}-action-{index}", self.id));
                let run = action.run;
                let element = if action.is_button {
                    let (background, border, foreground) = button_colors;
                    let button = Button::new(id, action.text).colors(background, border, foreground);
                    button.on_click(move |_, window, cx| run(window, cx)).into_any_element()
                } else {
                    LinkLabel::new(id, action.text).color(link_color).on_click(move |_, window, cx| run(window, cx)).into_any_element()
                };
                banner = banner.child(place(x, height).child(element));
                x += width + ACTIONS_GAP;
            }
            if has_more {
                let bounds = Rc::new(Cell::new(Bounds::default()));
                let link_bounds = bounds.clone();
                let state = state.clone();
                let hidden: Rc<[BannerAction]> = hidden.into();
                let link = LinkLabel::new(SharedString::from(format!("{}-more", self.id)), more_text)
                    .more_icon()
                    .color(link_color)
                    .on_click(move |_, window, cx| {
                        let entry = |(index, action): (usize, &BannerAction)| {
                            MenuEntry::Item(MenuItem::new(index.to_string(), action.text.clone()))
                        };
                        let entries = hidden.iter().enumerate().map(entry).collect();
                        let hidden = hidden.clone();
                        let choose = move |_: &mut State, id: SharedString, window: &mut Window, cx: &mut Context<State>| {
                            if let Some(action) = id.parse().ok().and_then(|index: usize| hidden.get(index)) {
                                let run = action.run.clone();
                                window.defer(cx, move |window, cx| run(window, cx));
                            }
                        };
                        let place = more_menu_place(link_bounds.get());
                        state.update(cx, |state, cx| ContextMenu::show(state, |state| &mut state.menu, entries, place, choose, window, cx));
                    });
                // The label is as high as the row, which the menu shows under.
                let area = div().absolute().left(px(x)).top(px(top)).w(px(more_size.0)).h(px(row)).child(measured(&bounds));
                banner = banner.child(area).child(place(x, more_size.1).child(link));
            }
            height = top + row;
        }

        // The buttons, from the right.
        let clicked = state.read(cx).clicked.as_ref().map(|(button, _)| *button);
        let mut right = BUTTON_INSET;
        let mut top_button = |name: &'static str, path: &'static str, tooltip: SharedString| {
            // It looks pressed for a moment once it was clicked, and not before.
            let background = if clicked == Some(name) { pressed } else { hover };
            let button = ActionButton::new(SharedString::from(format!("{}-{name}", self.id)), path)
                .size(px(BUTTON))
                .radius(radius)
                .hover_background(background)
                .pressed_background(background)
                .tooltip(tooltip);
            let place = div().absolute().right(px(right)).top(px(BUTTON_INSET));
            right += BUTTON + BUTTON_GAP;
            (place, button)
        };
        if self.closes {
            let tooltip = ActionTexts::message("messages.IdeBundle", "editor.banner.close.tooltip", &[], cx);
            let (place, button) = top_button("close", "expui/general/close.svg", tooltip.unwrap_or_else(|| "Close".into()));
            let (state, close) = (state.clone(), self.on_close);
            banner = banner.child(place.child(button.on_click(move |event, window, cx| {
                if crate::press::is_close_click(event) {
                    return;
                }
                state.update(cx, |state, cx| state.click("close", cx));
                if let Some(close) = &close {
                    close(window, cx);
                }
            })));
        }
        if let Some(menu) = self.menu {
            let (place, button) = top_button("menu", "expui/general/moreVertical.svg", menu.tooltip);
            let (state, entries, choose) = (state.clone(), menu.entries, menu.choose);
            banner = banner.child(place.child(button.on_click_bounds(move |bounds, window, cx| {
                let choose = choose.clone();
                let choose = move |_: &mut State, id: SharedString, window: &mut Window, cx: &mut Context<State>| {
                    let choose = choose.clone();
                    window.defer(cx, move |window, cx| choose(id, window, cx));
                };
                let at = crate::popup_window::underneath(*bounds, 0., cx);
                state.update(cx, |state, cx| {
                    state.click("menu", cx);
                    ContextMenu::show_list(state, |state| &mut state.menu, None, entries.clone(), at, choose, window, cx);
                });
            })));
        }
        if let Some((tooltip, run)) = self.gear {
            let (place, button) = top_button("gear", "expui/general/settings.svg", tooltip);
            let state = state.clone();
            banner = banner.child(place.child(button.on_click(move |event, window, cx| {
                if crate::press::is_close_click(event) {
                    return;
                }
                state.update(cx, |state, cx| state.click("gear", cx));
                run(window, cx);
            })));
        }
        banner.h(px(height + INSET)).children(state.read(cx).menu.render(window))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Modifiers, Render, TestAppContext, VisualTestContext};

    use super::*;
    use crate::list_popup::ListItem;

    #[test]
    fn links_that_do_not_fit_go_into_the_menu() {
        let (link, button) = (|width| (false, width), |width| (true, width));
        assert_eq!(arrange(&[link(50.), link(50.)], 40., 116.), (vec![true, true], false));
        assert_eq!(arrange(&[link(50.), link(50.)], 40., 115.), (vec![true, false], true));
        assert_eq!(arrange(&[link(50.), link(50.)], 40., 60.), (vec![false, false], true), "only the menu");
        // More than three show two at most, wherever there is room.
        assert_eq!(arrange(&[link(10.); 4], 40., 900.), (vec![true, true, false, false], true));
        assert_eq!(arrange(&[button(78.), link(50.), link(50.)], 40., 150.), (vec![true, false, false], true), "a button stays");
        assert_eq!(arrange(&[button(78.), button(78.)], 40., 100.), (vec![true, true], false));
    }

    type Log = Rc<RefCell<Vec<String>>>;

    struct Host(Log);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let log = |what: &'static str| {
                let log = self.0.clone();
                move |_: &mut Window, _: &mut App| log.borrow_mut().push(what.to_owned())
            };
            let chosen = self.0.clone();
            let items = vec![ListEntry::Item(ListItem::new("one", "One")), ListEntry::Item(ListItem::new("two", "Two"))];
            let banner = InlineBanner::new("banner", Status::Info, "Text", 100.)
                .on_close(log("close"))
                .gear("Configure", log("gear"))
                .menu("Options", items, move |id, _, _| chosen.borrow_mut().push(id.to_string()))
                .button("Go", log("go"))
                .link("Settings that are far too long for the banner", log("settings"));
            div().size_full().child(banner)
        }
    }

    #[gpui::test]
    fn buttons_links_and_menus_work(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let log = Log::default();
        let shown = log.clone();
        let (_, mut cx) = cx.add_window_view(move |_, _| Host(shown));
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        // Where the window that was opened last is in the banner's.
        let menu_at = |cx: &mut VisualTestContext| {
            let menu = *cx.windows().last().expect("the menu's window");
            let on_screen = menu.update(cx, |_, window, _| window.bounds().origin).expect("a window");
            let origin = on_screen - cx.update(|window, _| window.bounds().origin);
            (menu, (f32::from(origin.x), f32::from(origin.y)))
        };
        let click = |cx: &mut VisualTestContext, x: f32, y: f32| {
            cx.simulate_click(point(px(x), px(y)), Modifiers::default());
            cx.run_until_parked_with_frame();
            log.borrow_mut().drain(..).collect::<Vec<_>>()
        };
        // From the right: close, the menu and the gear, each 26 wide and 2 apart.
        assert_eq!(click(cx, MINIMUM_WIDTH - 7. - 13., 20.), ["close"]);
        assert_eq!(click(cx, MINIMUM_WIDTH - 7. - 2. * 28. - 13., 20.), ["gear"]);
        assert!(click(cx, MINIMUM_WIDTH - 7. - 28. - 13., 20.).is_empty());
        // Its texts start at the button's left (`calcHorizontalAlignment`).
        let (list, at) = menu_at(cx);
        let border = cx.update(|_, cx| crate::popup_window::border_inset(crate::popup_window::default_content_border(cx)));
        assert_eq!(at, (MINIMUM_WIDTH - 7. - 28. - 26. - 16. - border, 7. + 26. - border));
        VisualTestContext::from_window(list, cx).simulate_keystrokes("down enter");
        cx.run_until_parked_with_frame();
        assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), ["two"]);
        // Under the text: the button, and the menu with the link.
        let text = cx.update(|_, cx| {
            let theme = cx.theme();
            f32::from(crate::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).height as i16)
        });
        let (left, row) = (INSET + ICON + GAP, INSET + text.max(16.) + GAP + 17.);
        assert_eq!(click(cx, left + 20., row), ["go"]);
        assert!(click(cx, left + 78. + 16. + 5., row).is_empty());
        let (_, at) = menu_at(cx);
        // 2 under the row of the button, less the menu's own top inset and a pixel (`fixPopupLocation`).
        let button = cx.update(|_, cx| crate::button::height(cx));
        assert_eq!(at, (left + 78. + 16. - 10., INSET + text.max(16.) + GAP + button + 2. - 6. - 1.));
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked_with_frame();
        assert_eq!(*log.borrow(), ["settings"]);
    }
}
