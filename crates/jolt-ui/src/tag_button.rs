// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/execution/ui/TagButton.java
// - platform/platform-api/src/com/intellij/execution/ui/VariantTagFragment.java (VariantTagButton)
// - platform/platform-api/src/com/intellij/execution/ui/FragmentedSettingsBuilder.java (addTagPanel)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaButtonUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaButtonPainter.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/DarculaUIUtil.java (paintTag)

//! A tag for something that is on, which its cross or Delete takes away (`TagButton`), in the shape of a pill. It can have a value
//! to choose from a list (`VariantTagButton`). For several that are put in an order see [`crate::tag_row`].

use std::rc::Rc;

use gpui::{
    App, Bounds, ClickEvent, Div, ElementId, FocusHandle, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::action_button::{BoundsHandler, ClickHandler};
use crate::button::{self, INSETS, take_focus, with_focus};
use crate::darcula::{BW, LW};
use crate::drop_down_link::DropDownLink;
use crate::form::{Outline, outline_ring};
use crate::help_tooltip::HelpTooltip;
use crate::inplace_button::{self, InplaceButton};
use crate::java2d::{fill_even_odd, round_rectangle};
use crate::popup_menu::ActionTexts;
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics, icon};

const CLOSE: &str = "expui/general/closeSmall.svg";
/// `AllIcons.Actions.CloseDarkGrey`.
const CLOSE_HOVERED: &str = "actions/closeDarkGrey.svg";
/// `ourInset`.
const INSET: f32 = 3.;
const ICON: i32 = 16;
/// `AbstractButton.iconTextGap`.
const ICON_TEXT_GAP: i32 = 4;
/// `FragmentedSettingsBuilder.TAG_HGAP` and `TAG_VGAP`.
const PANEL_GAPS: (f32, f32) = (2., 6.);

type RemoveHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// The panel for a few tags, in as many rows as they need.
pub fn tags_panel() -> Div {
    let (across, down) = PANEL_GAPS;
    // `WrapLayout`: from the top, however high the panel is.
    div().flex().flex_wrap().content_start().items_center().px(px(across)).py(px(down)).gap_x(px(across)).gap_y(px(down))
}

#[derive(IntoElement)]
pub struct TagButton {
    id: ElementId,
    text: SharedString,
    icon: Option<SharedString>,
    choice: Option<(SharedString, BoundsHandler)>,
    outline: Option<Outline>,
    help: Option<HelpTooltip>,
    focus: Option<FocusHandle>,
    on_double_click: Option<ClickHandler>,
    on_remove: RemoveHandler,
}

/// Where the parts of a tag are, from its left.
struct Layout {
    text_width: f32,
    /// The room for the icon and the text, which are in its middle.
    room: f32,
    link: Option<(f32, f32)>,
    close: f32,
    width: f32,
}

impl TagButton {
    /// `on_remove` is for the cross and for Delete and Backspace: the owner then shows the tag no more.
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>, on_remove: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            icon: None,
            choice: None,
            outline: None,
            help: None,
            focus: None,
            on_double_click: None,
            on_remove: Rc::new(on_remove),
        }
    }

    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// The value that the tag stands for, after its name and a colon. `on_open` gets the bounds of the value's link, for a list of
    /// all values under it ([`DropDownLink::popup_point`]); after a choice the owner focuses the tag.
    pub fn choice(mut self, value: impl Into<SharedString>, on_open: impl Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.choice = Some((value.into(), Rc::new(on_open)));
        self
    }

    pub fn outline(mut self, outline: Option<Outline>) -> Self {
        self.outline = outline;
        self
    }

    pub fn help(mut self, help: HelpTooltip) -> Self {
        self.help = Some(help);
        self
    }

    pub fn focus_handle(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    pub fn on_double_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_double_click = Some(Rc::new(handler));
        self
    }

    fn label(&self) -> SharedString {
        match self.choice {
            Some(_) => format!("{}: ", self.text).into(),
            None => self.text.clone(),
        }
    }

    /// `layoutButtons`.
    fn layout(&self, window: &Window, cx: &App) -> Layout {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let text_width = f32::from(java_string_width(&self.label(), &font, theme.ui_font_size, window));
        let icon = if self.icon.is_some() { (ICON + ICON_TEXT_GAP) as f32 } else { 0. };
        let width = button::Button::width_around(text_width + icon) + inplace_button::SIZE - 2. * INSET;
        let close = width - inplace_button::SIZE - 3. * INSET;
        let link = self.choice.as_ref().map(|(value, _)| (close - 2. * INSET, DropDownLink::size(value, window, cx).0));
        let more = link.map_or(0., |(_, width)| width - 2. * INSET);
        // The cross is over the button, whose margin is as wide as it.
        let room = width - 2. * INSETS - inplace_button::SIZE;
        Layout { text_width, room, link, close: close + more, width: width + more }
    }

    pub fn size(&self, window: &Window, cx: &App) -> (f32, f32) {
        (self.layout(window, cx).width, button::height(cx))
    }
}

impl RenderOnce for TagButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = take_focus(&self.id, self.focus.clone(), true, window, cx);
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active();
        let (layout, height) = (self.layout(window, cx), button::height(cx));
        let label = self.label();
        let title = ActionTexts::message("messages.OptionsBundle", "tag.button.tooltip", &[], cx).unwrap_or_default();
        let theme = cx.theme();
        // `BasicButtonUI`: the icon and the text in the middle of their room, each half rounded down.
        let icon_room = if self.icon.is_some() { ICON + ICON_TEXT_GAP } else { 0 };
        let left = INSETS + (layout.room as i32 / 2 - (layout.text_width as i32 + icon_room) / 2) as f32;
        let body_height = (height - 2. * INSETS) as i32;
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let baseline = metrics.label_baseline(INSETS as i32, body_height);
        let fill = theme.color_or("Tag.background", 0xDFDFDF);
        let ring = outline_ring(self.outline, focused, cx);
        let border = match (self.outline, focused) {
            (Some(_), _) => ring.unwrap_or(fill),
            (None, true) => theme.color_or("Button.focusedBorderColor", 0x87AFDA),
            (None, false) => fill,
        };
        let mut button = div()
            .id(self.id.clone())
            .relative()
            .flex_none()
            .w(px(layout.width))
            .h(px(height))
            .child(pill(fill, border, ring))
            .children(self.icon.map(|path| {
                let top = INSETS + (body_height / 2 - ICON / 2) as f32;
                div().absolute().left(px(left)).top(px(top)).child(icon(path))
            }))
            .child(
                div()
                    .absolute()
                    .left(px(left + icon_room as f32))
                    .top(metrics.top_for_baseline(baseline))
                    .line_height(metrics.line_height())
                    .font(crate::fonts::ui_font(&theme.ui_font_family))
                    .text_size(theme.ui_font_size)
                    .text_color(theme.color_or("Button.foreground", 0xD1D3D9))
                    .whitespace_nowrap()
                    .child(label),
            );
        if let Some(help) = self.help {
            button = help.install_on(button, self.id.clone(), window, cx);
        }
        // Swing gives the focus of a component that goes to the next one, here past the tag's own link.
        let (removed, owner) = (self.on_remove, focus.clone());
        let remove: RemoveHandler = Rc::new(move |window, cx| {
            for _ in 0..2 {
                if owner.as_ref().is_some_and(|focus| focus.contains_focused(window, cx)) {
                    window.focus_next(cx);
                }
            }
            removed(window, cx);
        });
        let link_bounds = Rc::new(std::cell::Cell::new(Bounds::default()));
        let mut opens = None;
        if let (Some((value, on_open)), Some((left, width))) = (self.choice, layout.link) {
            let (measured, open, bounds) = (link_bounds.clone(), on_open.clone(), link_bounds.clone());
            opens = Some(Box::new(move |window: &mut Window, cx: &mut App| open(&bounds.get(), window, cx)) as button::DownHandler);
            let link = DropDownLink::new(format!("{}-value", self.id), value, move |bounds, window, cx| on_open(&bounds, window, cx));
            let area = gpui::canvas(move |area, _, _| measured.set(area), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
            let place = div().absolute().left(px(left)).top_0().w(px(width)).h(px(height)).child(area);
            button = button.child(place.child(link.height(height)));
        }
        let close = InplaceButton::new(format!("{}-close", self.id), CLOSE).hovered(CLOSE_HOVERED);
        let pressed = remove.clone();
        let close = close.on_click(move |_, window, cx| pressed(window, cx));
        let close = close.help(
            HelpTooltip::new(title).shortcut(Some(crate::keymap_text::shortcut_text(&[(false, false, false, false, "backspace")]).into())),
        );
        let close_top = INSET_BELOW_MIDDLE + ((height - inplace_button::SIZE) / 2.).floor();
        if let Some(focus) = focus {
            button = with_focus(button, focus, opens).on_key_down(move |event, window, cx| {
                if matches!(event.keystroke.key.as_str(), "backspace" | "delete") {
                    cx.stop_propagation();
                    remove(window, cx);
                }
            });
        }
        if let Some(handler) = self.on_double_click {
            button = button.on_click(move |event, window, cx| {
                if event.click_count() == 2 && !event.is_keyboard() {
                    handler(event, window, cx);
                }
            });
        }
        button.child(div().absolute().left(px(layout.close)).top(px(close_top)).child(close))
    }
}

/// The cross is one lower than the middle.
const INSET_BELOW_MIDDLE: f32 = 1.;

/// The body, a ring around it if it has the focus or an outline, and its border.
fn pill(fill: Hsla, border: Hsla, ring: Option<Hsla>) -> impl IntoElement {
    let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let area = bounds.map(f32::from);
        let shape = |inset: f32, arc: f32| {
            let (width, height) = (area.size.width - 2. * inset, area.size.height - 2. * inset);
            round_rectangle(area.origin.x + inset, area.origin.y + inset, width, height, arc, arc)
        };
        let height = area.size.height;
        // It is all a point in from the bounds.
        fill_even_odd(&shape(1. + BW, height - 2. - 2. * BW), fill, bounds, window, cx);
        if let Some(color) = ring {
            let ring = [shape(1., height - 2.), shape(1. + BW, height - 2. - 2. * BW)].concat();
            fill_even_odd(&ring, color, bounds, window, cx);
        }
        let arc = height - 2. * BW - 2. * LW;
        fill_even_odd(&[shape(1. + BW, arc), shape(1. + BW + LW, arc - LW)].concat(), border, bounds, window, cx);
    };
    gpui::canvas(|_, _, _| {}, paint).absolute().size_full()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, Modifiers, Render, TestAppContext, point};

    use super::*;

    /// Tags by their names, and what was done with them.
    struct Tags {
        names: Vec<&'static str>,
        focus: Vec<FocusHandle>,
        done: Rc<RefCell<Vec<String>>>,
    }

    impl Render for Tags {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            tags_panel().w(px(400.)).children(self.names.clone().into_iter().enumerate().map(|(index, name)| {
                let (opened, edited, this) = (self.done.clone(), self.done.clone(), cx.weak_entity());
                let remove = move |_: &mut Window, cx: &mut App| {
                    _ = this.update(cx, |this, cx| {
                        this.names.retain(|other| *other != name);
                        this.focus.remove(index);
                        cx.notify();
                    });
                };
                TagButton::new(name, name, remove)
                    .focus_handle(self.focus[index].clone())
                    .choice("Value", move |_, _, _| opened.borrow_mut().push(format!("open {name}")))
                    .on_double_click(move |_, _, _| edited.borrow_mut().push(format!("edit {name}")))
            }))
        }
    }

    #[gpui::test]
    fn a_tag_is_removed_by_its_cross_and_by_keys(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let done = Rc::new(RefCell::new(Vec::new()));
        let kept = done.clone();
        let (tags, mut cx) = cx.add_window_view(|_, cx| Tags {
            names: vec!["A", "B", "C", "D"],
            focus: (0..4).map(|_| cx.focus_handle()).collect(),
            done: kept,
        });
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        let names = |cx: &mut gpui::VisualTestContext| tags.read_with(cx, |tags, _| tags.names.concat());
        let focused = |cx: &mut gpui::VisualTestContext| {
            let focus = tags.read_with(cx, |tags, _| tags.focus.clone());
            cx.update(|window, _| focus.iter().position(|focus| focus.is_focused(window)))
        };
        let first = cx.update(|window, cx| {
            let tag = TagButton::new("A", "A", |_, _| {}).choice("Value", |_, _, _| {});
            tag.layout(window, cx).close
        });
        // A press on the name focuses the tag, two edit it, and Down opens its values.
        let name = point(px(2. + 20.), px(6. + 17.));
        cx.simulate_click(name, Modifiers::none());
        assert_eq!(focused(cx), Some(0));
        cx.simulate_event(gpui::MouseDownEvent { position: name, click_count: 2, ..Default::default() });
        cx.simulate_event(gpui::MouseUpEvent { position: name, click_count: 2, ..Default::default() });
        cx.simulate_keystrokes("down");
        assert_eq!(done.borrow().as_slice(), ["edit A", "open A"]);
        // The focus goes on with the tag that has it.
        cx.simulate_keystrokes("delete");
        cx.run_until_parked_with_frame();
        assert_eq!((names(cx), focused(cx)), ("BCD".into(), Some(0)));
        cx.simulate_keystrokes("backspace");
        cx.run_until_parked_with_frame();
        assert_eq!((names(cx), focused(cx)), ("CD".into(), Some(0)));
        // The cross is not the tag: it doesn't focus it.
        cx.update(|window, cx| window.blur(cx));
        cx.simulate_click(point(px(2. + first + 8.), px(6. + 18.)), Modifiers::none());
        cx.run_until_parked_with_frame();
        assert_eq!((names(cx), focused(cx)), ("D".into(), None));
    }
}
