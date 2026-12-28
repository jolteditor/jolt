// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/SplitterWithSecondHideable.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/PseudoSplitter.java
// - platform/platform-impl/src/com/intellij/ui/AbstractTitledSeparatorWithIcon.java

//! Two parts one over the other, with a titled line between them (`SplitterWithSecondHideable`): a click on the title folds the lower
//! part away, and another one shows it again. While it shows, the line can be dragged.
//!
//! The upper part keeps its height as the lower one comes and goes, if the owner makes the window higher and lower by what
//! [`FoldingSplitterEvent`] says. It keeps it too as the splitter gets another height.

use gpui::{
    AnyView, App, Context, EventEmitter, FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    SharedString, Styled as _, Window, div, px,
};

use crate::splitter::{DividerDrag, DividerMove, DividerZone};
use crate::text_metrics::java_string_width;
use crate::titled_separator::horizontal_separator;
use crate::{ActiveTheme as _, FontMetrics};

/// The titled line's border.
const TOP: i32 = 3;
const BOTTOM: i32 = 5;
const RIGHT: f32 = 5.;
/// The insets of the line's cell and of the empty panel's below it.
const CELL_TOP: i32 = 3;
/// The title's inset at its right.
const TITLE_GAP: f32 = 8.;
const ICON_SIZE: f32 = 16.;
/// `JLabel.getIconTextGap`.
const ICON_TEXT_GAP: f32 = 4.;
/// A `JSeparator`'s height.
const LINE_HEIGHT: i32 = 3;
/// The least and the greatest share of the upper part (`PseudoSplitter.doLayout`).
const SHARES: (f32, f32) = (0.05, 0.95);

/// The lower part has come or gone (`OnOffListener`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FoldingSplitterEvent {
    /// It shows, and needs this much more height.
    Opened(f32),
    /// It is gone, and leaves this much.
    Folded(f32),
}

/// Where the titled line is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// At the lower edge: there is no lower part.
    Folded,
    /// At a share of the height, till it is laid out.
    Share(f32),
    /// Below an upper part of this height (`myFirstFixedSize`).
    Below(f32),
}

/// The heights, without the parts.
#[derive(Clone, Copy, Debug)]
struct Heights {
    place: Place,
    initial_share: f32,
    /// The share before the lower part was folded.
    previous_share: Option<f32>,
    /// The upper part's share, its height and the lower one's, as last laid out.
    share: f32,
    first: f32,
    second: f32,
}

impl Heights {
    fn new(initial_share: f32) -> Self {
        Self { place: Place::Folded, initial_share, previous_share: None, share: 1., first: 0., second: 0. }
    }

    /// The upper part's height in `total`, with a line `line` high.
    fn lay_out(&mut self, total: f32, line: f32) -> f32 {
        let room = (total - line).max(0.);
        self.share = match self.place {
            Place::Folded => 1.,
            Place::Share(share) => {
                let first = (share * room).trunc();
                self.place = Place::Below(first);
                (first / room.max(1.)).clamp(SHARES.0, SHARES.1)
            }
            Place::Below(first) => (first / room.max(1.)).clamp(SHARES.0, SHARES.1),
        };
        self.first = (self.share * room).round();
        self.second = room - self.first;
        self.first
    }

    fn shares(&self) -> f32 {
        self.previous_share.unwrap_or(self.initial_share)
    }

    fn toggle(&mut self) -> FoldingSplitterEvent {
        if self.place == Place::Folded {
            let share = self.shares();
            self.place = Place::Below(self.first);
            FoldingSplitterEvent::Opened(((1. - share) * self.first / share).trunc())
        } else {
            self.previous_share = Some(self.share);
            self.place = Place::Folded;
            FoldingSplitterEvent::Folded(self.second)
        }
    }

    fn drag_to(&mut self, position: f32, total: f32) {
        if self.place != Place::Folded {
            // `DividerImpl`: the mouse's place in all of the height, the line's included.
            self.place = Place::Share((position / total.max(1.)).clamp(0., 1.));
        }
    }
}

pub struct FoldingSplitter {
    title: SharedString,
    first: AnyView,
    second: AnyView,
    heights: Heights,
    /// The button that is down on the title.
    pressed: Option<MouseButton>,
}

impl EventEmitter<FoldingSplitterEvent> for FoldingSplitter {}

impl FoldingSplitter {
    /// With the lower part folded. `share` is the upper part's once the lower one shows for the first time.
    pub fn new(title: impl Into<SharedString>, first: AnyView, second: AnyView, share: f32) -> Self {
        Self { title: title.into(), first, second, heights: Heights::new(share), pressed: None }
    }

    /// With the lower part showing from the start (`initOn`, `setInitialProportion`).
    pub fn open(mut self) -> Self {
        self.heights.place = Place::Share(self.heights.shares());
        self
    }

    pub fn is_open(&self) -> bool {
        self.heights.place != Place::Folded
    }

    /// The upper part's share while the lower one shows, to remember (`getUsedProportion`); none before it ever did.
    pub fn used_share(&self) -> Option<f32> {
        if self.is_open() { Some(self.heights.share) } else { self.heights.previous_share }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        cx.emit(self.heights.toggle());
        cx.notify();
    }

    fn metrics(cx: &App) -> FontMetrics {
        let theme = cx.theme();
        FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx)
    }

    /// The height of the titled line with its border.
    pub fn line_height(cx: &App) -> f32 {
        (TOP + Self::metrics(cx).height.max(ICON_SIZE as i32) + CELL_TOP + BOTTOM) as f32
    }

    fn drag(&mut self, drag: &DividerDrag, shift: f32, cx: &mut Context<Self>) {
        let (at, total) = (f32::from(drag.at.y - drag.bounds.origin.y), f32::from(drag.bounds.size.height));
        match drag.by {
            DividerMove::Dragged => self.heights.drag_to(at - shift, total),
            DividerMove::Centered => self.heights.drag_to(total / 2., total),
            DividerMove::Dropped => return,
        }
        cx.notify();
    }
}

impl Render for FoldingSplitter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        crate::size_aware(move |size, window, cx| {
            let line_height = Self::line_height(cx);
            let first = this.update(cx, |this, _| this.heights.lay_out(size.height.into(), line_height));
            let (title, parts, is_open) = {
                let this = this.read(cx);
                (this.title.clone(), [this.first.clone(), this.second.clone()], this.is_open())
            };
            let theme = cx.theme();
            let metrics = Self::metrics(cx);
            let row = metrics.height.max(ICON_SIZE as i32);
            let font = crate::fonts::ui_font(&theme.ui_font_family);
            let text_width = f32::from(java_string_width(&title, &font, theme.ui_font_size, window));
            let title_width = ICON_SIZE + ICON_TEXT_GAP + text_width;
            let line_left = title_width + TITLE_GAP;
            let line_top = (TOP + CELL_TOP + (row - CELL_TOP - LINE_HEIGHT) / 2) as f32;
            let icon = if is_open { "expui/general/chevronDown.svg" } else { "expui/general/chevronRight.svg" };
            let icon_top = TOP as f32 + ((row as f32 - ICON_SIZE) / 2.).floor();
            let color = theme.color_or("Label.foreground", 0xD1D3D9);
            let baseline = metrics.label_baseline(TOP, row);
            let label = div()
                .absolute()
                .left_0()
                .top(px(first))
                .w(px(title_width))
                .h(px((TOP + row) as f32))
                .child(div().absolute().left_0().top(px(icon_top)).child(crate::icon(icon).size(px(ICON_SIZE))))
                .child(crate::form::text_at(title, ICON_SIZE + ICON_TEXT_GAP, baseline, theme.ui_font_size, color, cx));
            let line = div().absolute().left(px(line_left)).right(px(RIGHT)).top(px(first + line_top)).child(horizontal_separator(cx));
            let part = |view: &AnyView, top: f32, height: f32| {
                div().absolute().left_0().right_0().top(px(top)).h(px(height)).overflow_hidden().child(view.clone())
            };
            let second = is_open.then(|| part(&parts[1], first + line_height, f32::from(size.height) - first - line_height));
            // The line takes the drag as if the mouse were as far above it as it is below the divider's top.
            let zones = is_open.then(|| {
                let zone = |id: &'static str, zone: std::ops::Range<f32>, shift: f32| {
                    let this = this.clone();
                    DividerZone::new(id, true, first + zone.start..first + zone.end, move |drag, _, cx| {
                        this.update(cx, |this, cx| this.drag(drag, shift, cx))
                    })
                    .centered_by_clicks_on(first + zone.start..first + zone.end)
                };
                let on_line = zone("line", line_top..line_top + LINE_HEIGHT as f32, line_top);
                let on_line = div().absolute().left(px(line_left)).right(px(RIGHT)).top_0().bottom_0().child(on_line);
                div().absolute().size_full().child(zone("divider", 0.0..line_height, 0.)).child(on_line)
            });
            let released = |this: &gpui::Entity<Self>, button: MouseButton| {
                let this = this.clone();
                move |cx: &mut App| {
                    this.update(cx, |this, cx| {
                        if this.pressed.take_if(|pressed| *pressed == button).is_some() {
                            this.toggle(cx);
                        }
                    });
                }
            };
            let label = label.id("title").cursor_pointer().block_mouse_except_scroll();
            // `mouseReleased`: of any button, and wherever the mouse is by then.
            let label = [MouseButton::Left, MouseButton::Middle, MouseButton::Right].into_iter().fold(label, |label, button| {
                let (pressed, over, elsewhere) = (this.clone(), released(&this, button), released(&this, button));
                label
                    .on_mouse_down(button, move |_, _, cx| pressed.update(cx, |this, _| this.pressed = Some(button)))
                    .on_mouse_up(button, move |_, _, cx| over(cx))
                    .on_mouse_up_out(button, move |_, _, cx| elsewhere(cx))
            });
            div()
                .relative()
                .size_full()
                .bg(theme.color_or("Panel.background", 0x191A1C))
                .child(part(&parts[0], 0., first))
                .children(second)
                .child(line)
                .children(zones)
                .child(label)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the reference's went through, 200 high with a line of 28.
    #[test]
    fn the_upper_part_keeps_its_height() {
        let mut heights = Heights::new(0.6);
        assert_eq!(heights.lay_out(200., 28.), 172.);
        assert_eq!(heights.toggle(), FoldingSplitterEvent::Opened(114.));
        // The owner hasn't made room yet.
        assert_eq!((heights.lay_out(200., 28.), heights.second), (163., 9.));
        assert_eq!((heights.lay_out(326., 28.), heights.second), (172., 126.));
        // The mouse at 89 of 326, then beyond both ends.
        heights.drag_to(89., 326.);
        assert_eq!((heights.lay_out(326., 28.), heights.share), (81., 0.27181208));
        heights.drag_to(-500., 326.);
        assert_eq!((heights.lay_out(326., 28.), heights.second), (15., 283.));
        heights.drag_to(900., 326.);
        assert_eq!((heights.lay_out(326., 28.), heights.second), (283., 15.));
        heights.drag_to(163., 326.);
        assert_eq!((heights.lay_out(326., 28.), heights.second), (149., 149.));
        assert_eq!((heights.lay_out(400., 28.), heights.second), (149., 223.));
        assert_eq!(heights.toggle(), FoldingSplitterEvent::Folded(223.));
        assert_eq!(heights.lay_out(400., 28.), 372.);
        assert_eq!(heights.toggle(), FoldingSplitterEvent::Opened(556.));
        assert_eq!((heights.lay_out(400., 28.), heights.second), (353., 19.));
    }

    struct Nothing;

    impl Render for Nothing {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    #[gpui::test]
    fn the_title_folds_and_the_line_drags(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext as _, Modifiers, point};
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (splitter, mut cx) = cx.add_window_view(|_, cx| {
            let [first, second] = [0; 2].map(|_| AnyView::from(cx.new(|_| Nothing)));
            FoldingSplitter::new("Diff", first, second, 0.5)
        });
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(300.), px(400.)));
        cx.run_until_parked_with_frame();
        let line = cx.update(|_, cx| FoldingSplitter::line_height(cx));
        let state = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked_with_frame();
            splitter.read_with(cx, |splitter, _| (splitter.is_open(), splitter.heights.first))
        };
        let press = |button: MouseButton, from: f32, to: f32, x: f32, cx: &mut gpui::VisualTestContext| {
            cx.simulate_mouse_down(point(px(x), px(from)), button, Modifiers::default());
            cx.simulate_mouse_move(point(px(x), px(to)), button, Modifiers::default());
            cx.simulate_mouse_up(point(px(x), px(to)), button, Modifiers::default());
        };
        let folded = 400. - line;
        assert_eq!(state(cx), (false, folded));
        // Nothing to drag, and a press beside the title does nothing.
        press(MouseButton::Left, folded + 2., 100., 200., cx);
        assert_eq!(state(cx), (false, folded));
        press(MouseButton::Left, folded + 6., folded + 6., 10., cx);
        let open = state(cx);
        assert!(open.0);
        // By the divider, then by its line, which comes up to the mouse.
        press(MouseButton::Left, open.1 + 1., 200., 200., cx);
        let half = ((200. / 400. * folded) as i32) as f32;
        assert_eq!(state(cx), (true, half));
        let row = line - (TOP + CELL_TOP + BOTTOM) as f32;
        let line_top = (TOP + CELL_TOP) as f32 + ((row - (CELL_TOP + LINE_HEIGHT) as f32) / 2.).floor();
        press(MouseButton::Left, half + line_top + 1., 200., 200., cx);
        assert_eq!(state(cx), (true, (((200. - line_top) / 400. * folded) as i32) as f32));
        // Any button, let go anywhere.
        let first = state(cx).1;
        press(MouseButton::Right, first + 6., 20., 10., cx);
        assert_eq!(state(cx), (false, folded));
        assert_eq!(splitter.read_with(cx, |splitter, _| splitter.used_share()).map(|share| (share * folded).round()), Some(first));
    }

    #[test]
    fn one_that_is_open_from_the_start_has_its_share() {
        let mut heights = Heights { place: Place::Share(0.6), ..Heights::new(0.6) };
        assert_eq!((heights.lay_out(200., 28.), heights.second), (103., 69.));
    }
}
