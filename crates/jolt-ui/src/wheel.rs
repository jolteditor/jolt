//! How far the mouse's wheel turned, as Java's wheel events count it.

use gpui::ScrollDelta;

/// `MouseWheelEvent.getScrollAmount`: the units to scroll for each turn.
pub const SCROLL_AMOUNT: i32 = 3;
/// How many pixels of a precise wheel or a trackpad are a turn of a wheel by one.
const PIXELS_PER_TURN: f32 = 10.;

/// The part of a turn that is left until the next event.
#[derive(Default, Clone, Copy, Debug)]
pub struct Wheel(f32);

impl Wheel {
    /// `getWheelRotation`: the whole turns, positive down.
    pub fn turn(&mut self, delta: &ScrollDelta) -> i32 {
        self.0 -= match delta {
            ScrollDelta::Lines(lines) => lines.y,
            // `WHEEL_BLOCK_SCROLL`: a turn is a page.
            ScrollDelta::Pages(pages) => pages.y,
            ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / PIXELS_PER_TURN,
        };
        let turned = self.0.trunc();
        self.0 -= turned;
        turned as i32
    }
}
