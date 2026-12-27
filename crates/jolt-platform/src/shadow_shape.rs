//! How the shadow around a window on Wayland looks (`window_shadow`).
//!
//! The Java runtime draws it for IntelliJ, with nothing about it in IntelliJ's own code. Its license isn't one to port from, so what is
//! here was worked out from how the shadow looks: over a white ground every pixel around a frame and a popup is within two levels of 255.
//! The shadow is the window's shape in black, blurred by a square twice as wide as the shadow reaches.

/// How a shadow looks, in the system's units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLook {
    /// How far it reaches.
    reach: usize,
    /// How round the corners are of what is blurred. Those of the window may be square.
    radius: f32,
    /// How dark it would be under the middle of the window.
    strength: f32,
}

impl ShadowLook {
    /// A frame's or a dialog's.
    pub fn of_frame(is_active: bool) -> Self {
        Self { reach: 10, radius: 10.5, strength: if is_active { 0.627 } else { 0.25 } }
    }

    pub const POPUP: Self = Self { reach: 5, radius: 5.5, strength: 0.25 };

    /// How far into the window from a corner the shadow differs from that of a straight edge.
    fn corner(self) -> usize {
        self.reach + self.radius as usize + 2
    }

    /// How dark each pixel is, by row, of a window and of what is around it as far as the shadow reaches.
    fn shades(self, width: usize, height: usize) -> Vec<u8> {
        let (across, down) = (width + 2 * self.reach, height + 2 * self.reach);
        let mut shape = vec![0.; across * down];
        for y in 0..height {
            for x in 0..width {
                let shown = covered(from_side(x, width), from_side(y, height), self.radius);
                shape[(y + self.reach) * across + x + self.reach] = shown;
            }
        }
        let rows = (0..down).flat_map(|y| self.blurred(across, |x| shape[y * across + x])).collect::<Vec<_>>();
        let columns = (0..across).map(|x| self.blurred(down, |y| rows[y * across + x])).collect::<Vec<_>>();
        let shade = |value: f32| (value * self.strength * 255. + 0.001) as u8;
        (0..down).flat_map(|y| columns.iter().map(move |column| shade(column[y]))).collect()
    }

    /// The average of twice the reach around each: one less after it than before, which is why IntelliJ's shadow reaches a pixel less far
    /// to the left and the top.
    fn blurred(self, count: usize, value: impl Fn(usize) -> f32) -> Vec<f32> {
        let mut until = vec![0.];
        for at in 0..count {
            until.push(until[at] + value(at));
        }
        let average = |at: usize| (until[(at + self.reach).min(count)] - until[at.saturating_sub(self.reach)]) / (2 * self.reach) as f32;
        (0..count).map(average).collect()
    }
}

/// How far a pixel's middle is from the nearer end of a side. The round corners are a quarter of a pixel farther right and down than the
/// straight sides.
fn from_side(at: usize, length: usize) -> f32 {
    (at as f32 + 0.25).min((length - 1 - at) as f32 + 0.75)
}

/// How much of a pixel is in a shape with round corners, by how far its middle is from the sides.
fn covered(x: f32, y: f32, radius: f32) -> f32 {
    const PARTS: usize = 8;
    let inside = (0..PARTS * PARTS).filter(|part| {
        let from_center = |at: f32, part: usize| {
            let from_side = at - 0.5 + (part as f32 + 0.5) / PARTS as f32;
            (radius - from_side.max(0.)).max(0.)
        };
        from_center(x, part / PARTS).hypot(from_center(y, part % PARTS)) <= radius
    });
    inside.count() as f32 / (PARTS * PARTS) as f32
}

/// A part of what is around a window, from the window's top left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub x: i32,
    pub y: i32,
    pub width: usize,
    pub height: usize,
}

/// What of the shadow can be seen: all but the middle of the window. The corners reach into it, for those that are round.
pub fn parts(look: ShadowLook, width: usize, height: usize) -> [Part; 4] {
    let (reach, all) = (look.reach as i32, width + 2 * look.reach);
    let into = (look.corner()).min(height / 2);
    let between = height - 2 * into;
    [
        Part { x: -reach, y: -reach, width: all, height: look.reach + into },
        Part { x: -reach, y: (height - into) as i32, width: all, height: look.reach + into },
        Part { x: -reach, y: into as i32, width: look.reach, height: between },
        Part { x: width as i32, y: into as i32, width: look.reach, height: between },
    ]
}

/// The pixels of the parts one after another, as `wl_shm` has them (`Argb8888`, multiplied by their alpha).
pub fn pixels(look: ShadowLook, width: usize, height: usize, parts: &[Part]) -> Vec<u8> {
    // All of a larger window is like a small one with its middle stretched.
    let least = 2 * look.corner() + 1;
    let small = (width.min(least), height.min(least));
    let shades = look.shades(small.0, small.1);
    let across = small.0 + 2 * look.reach;
    let from = |at: i32, size: usize, small: usize| {
        let (at, kept) = ((at + look.reach as i32) as usize, look.reach + small / 2);
        let after = size + 2 * look.reach - at;
        if at < kept {
            at
        } else if after <= kept {
            small + 2 * look.reach - after
        } else {
            kept
        }
    };
    let mut pixels = Vec::with_capacity(parts.iter().map(|part| part.width * part.height * 4).sum());
    for part in parts {
        for y in part.y..part.y + part.height as i32 {
            let row = from(y, height, small.1) * across;
            pixels.extend((part.x..part.x + part.width as i32).flat_map(|x| [0, 0, 0, shades[row + from(x, width, small.0)]]));
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Around IntelliJ's windows on a white ground: how much darker it is so far out from a corner of the window's.
    #[test]
    fn a_shadow_is_as_intellij_has_it() {
        const SIZE: i32 = 100;
        let shade = |look: ShadowLook, (at_left, at_top): (bool, bool), x: i32, y: i32| {
            let shades = look.shades(SIZE as usize, SIZE as usize);
            let at = |out: i32, is_first: bool| (look.reach as i32 + if is_first { -out } else { SIZE - 1 + out }) as usize;
            i32::from(shades[at(y, at_top) * (SIZE as usize + 2 * look.reach) + at(x, at_left)])
        };
        let straight =
            |look: ShadowLook, first: bool| (1..=look.reach as i32).map(|out| shade(look, (first, first), out, -40)).collect::<Vec<_>>();
        assert_eq!(straight(ShadowLook::of_frame(true), false), [79, 71, 63, 55, 47, 39, 31, 23, 15, 7]);
        assert_eq!(straight(ShadowLook::of_frame(true), true), [71, 63, 55, 47, 39, 31, 23, 15, 7, 0]);
        assert_eq!(straight(ShadowLook::of_frame(false), false), [31, 28, 25, 22, 19, 15, 12, 9, 6, 3]);
        assert_eq!(straight(ShadowLook::POPUP, false), [31, 25, 19, 12, 6]);
        assert_eq!(straight(ShadowLook::POPUP, true), [25, 19, 12, 6, 0]);
        let near = |look: ShadowLook, corner: (bool, bool), places: &[(i32, i32)], measured: &[i32]| {
            for (&(x, y), dark) in places.iter().zip(measured) {
                let found = shade(look, corner, x, y);
                assert!((found - dark).abs() <= 2, "{found} instead of {dark} at {x}, {y} from {corner:?}");
            }
        };
        let (frame, places) = (ShadowLook::of_frame(true), [(1, -10), (1, -5), (1, 0), (3, 3), (5, 0), (5, 5)]);
        near(frame, (true, true), &places, &[60, 43, 25, 9, 10, 2]);
        near(frame, (false, true), &places, &[70, 50, 30, 14, 15, 4]);
        near(frame, (true, false), &places, &[65, 47, 29, 13, 13, 4]);
        near(frame, (false, false), &places, &[75, 57, 37, 18, 19, 7]);
        let places = [(1, -4), (1, 0), (1, 1), (2, 2), (3, 3)];
        near(ShadowLook::POPUP, (false, true), &places, &[24, 11, 8, 3, 0]);
        near(ShadowLook::POPUP, (false, false), &places, &[28, 15, 12, 7, 2]);
    }

    #[test]
    fn the_parts_go_around_the_window() {
        let look = ShadowLook::POPUP;
        for (width, height) in [(300, 200), (40, 30), (12, 7), (1, 1)] {
            let (reach, whole) = (look.reach as i32, look.shades(width, height));
            let parts = parts(look, width, height);
            let pixels = pixels(look, width, height, &parts);
            let mut drawn = pixels.chunks_exact(4).map(|pixel| pixel[3]);
            let mut seen = vec![0; whole.len()];
            for part in parts {
                for y in part.y..part.y + part.height as i32 {
                    for x in part.x..part.x + part.width as i32 {
                        let at = (y + reach) as usize * (width + 2 * look.reach) + (x + reach) as usize;
                        assert_eq!(drawn.next(), Some(whole[at]), "at {x}, {y} of {width} by {height}");
                        seen[at] += 1;
                    }
                }
            }
            // Every pixel outside is in just one of them.
            for (at, count) in seen.iter().enumerate() {
                let (x, y) = (at % (width + 2 * look.reach), at / (width + 2 * look.reach));
                let is_inside = (look.reach..look.reach + width).contains(&x) && (look.reach..look.reach + height).contains(&y);
                assert!(*count == 1 || is_inside && *count == 0, "{count} times at {x}, {y} of {width} by {height}");
            }
        }
    }
}
