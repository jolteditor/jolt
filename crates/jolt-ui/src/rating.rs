// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/plugins/RatesPanel.java.

//! A rating in stars (`RatesPanel`): five of them, the last one that counts filled as far as it goes.

use gpui::{App, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div, px};

/// `MAX_RATE`.
pub const STARS: usize = 5;
/// The size of a star, and so the height of them all.
pub const STAR: f32 = 11.;

/// A star that is filled by none, one, … or nine tenths.
const FILLED: [Option<&str>; 10] = [
    None,
    Some("ide/rating1.svg"),
    Some("ide/rating1.svg"),
    Some("ide/rating2.svg"),
    Some("ide/rating2.svg"),
    Some("ide/rating3.svg"),
    Some("ide/rating3.svg"),
    Some("ide/rating4.svg"),
    Some("ide/rating4.svg"),
    Some(FULL),
];
const FULL: &str = "ide/rating.svg";

#[derive(IntoElement)]
pub struct Rating(f64);

impl Rating {
    /// From 0 to [`STARS`].
    pub fn new(rating: f64) -> Self {
        Self(rating.clamp(0., STARS as f64))
    }

    /// The icon of a star, or none for a gray one.
    fn star(&self, index: usize) -> Option<&'static str> {
        match index.cmp(&(self.0 as usize)) {
            std::cmp::Ordering::Less => Some(FULL),
            std::cmp::Ordering::Equal => FILLED[(self.0 * 10.) as usize % 10],
            std::cmp::Ordering::Greater => None,
        }
    }
}

impl RenderOnce for Rating {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let stars = (0..STARS).map(move |index| {
            let icon = self.star(index);
            crate::icon(icon.unwrap_or(FULL)).area(px(STAR), px(STAR)).disabled(icon.is_none())
        });
        div().flex().flex_none().w(px(STARS as f32 * STAR)).h(px(STAR)).children(stars)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_star_is_filled_in_part() {
        let icons = |rating| std::array::from_fn::<_, STARS, _>(|index| Rating::new(rating).star(index).map_or("", |icon| &icon[10..]));
        assert_eq!(icons(0.), ["", "", "", "", ""]);
        assert_eq!(icons(2.3), [".svg", ".svg", "2.svg", "", ""]);
        assert_eq!(icons(4.9), [".svg", ".svg", ".svg", ".svg", ".svg"]);
        assert_eq!(icons(5.), [".svg"; 5]);
    }
}
