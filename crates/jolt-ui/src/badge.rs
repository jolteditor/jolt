// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/components/Badge.kt.

//! A word in a pill (`Badge`), such as "New" or "Beta". The common words have their own colors, so that they look the same
//! everywhere; another word gets [`BadgeColor::BlueSecondary`] unless its meaning asks for a different one. It is an icon: it
//! doesn't react to the mouse.

use gpui::{AnyElement, App, FontWeight, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, px};

use crate::popup_menu::ActionTexts;
use crate::text_metrics::{FontMetrics, TextSource, integer_string_width};
use crate::{ActiveTheme as _, form::text_at};

/// `getIconHeight`, and `hPad`.
pub const HEIGHT: f32 = 16.;
const PADDING: f32 = 6.;

/// `Badge.ColorType`: how much attention it asks for, and what it means.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BadgeColor {
    /// A lot of attention, such as "New".
    Blue,
    /// Some attention, for anything.
    #[default]
    BlueSecondary,
    /// Success or money that needs more attention, such as "Free".
    Green,
    /// Success or money, such as "Trial" or "Active".
    GreenSecondary,
    /// Something unusual, such as "Beta".
    PurpleSecondary,
    /// Little attention.
    GraySecondary,
}

impl BadgeColor {
    pub const ALL: [Self; 6] =
        [Self::Blue, Self::BlueSecondary, Self::Green, Self::GreenSecondary, Self::PurpleSecondary, Self::GraySecondary];

    /// `enabledColorPair`: the start of its theme keys, its text's color and its background's where the theme has none, for
    /// light themes and dark ones.
    fn keys(self) -> (&'static str, (u32, u32), (u32, u32)) {
        match self {
            Self::Blue => ("blue", (0xFFFFFF, 0x212326), (0x3871E1, 0x538AF9)),
            Self::BlueSecondary => ("blueSecondary", (0x2F5EB9, 0xD0DFFE), (0x3871E1, 0x2E4D89)),
            Self::Green => ("green", (0xFFFFFF, 0x212326), (0x338555, 0x4E9D6C)),
            Self::GreenSecondary => ("greenSecondary", (0x2A6E47, 0xCDE5D1), (0x338555, 0x29583C)),
            Self::PurpleSecondary => ("purpleSecondary", (0x6C4EBB, 0xE2DBFC), (0x8060DB, 0x574092)),
            Self::GraySecondary => ("graySecondary", (0x73767C, 0xB5B7BD), (0x73767C, 0xB5B7BD)),
        }
    }
}

/// How a component that is disabled turns its icons gray.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Filter {
    /// `LookAndFeel.getDisabledIcon`, by the theme.
    Disabled,
    /// `IconUtil.desaturate`.
    Desaturated,
}

#[derive(Clone, Debug, IntoElement, PartialEq)]
pub struct Badge {
    text: SharedString,
    color: BadgeColor,
    enabled: bool,
    /// What is done to the whole pill, which isn't what a disabled badge looks like.
    filter: Option<Filter>,
    /// On graphics set up for fractional metrics, such as a menu's, which spread its letters.
    on_painter: bool,
}

impl Badge {
    /// A word of its own. For "New", "Alpha", "Beta", "Trial" and "Free", use their own functions.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into(), color: BadgeColor::default(), enabled: true, filter: None, on_painter: false }
    }

    pub fn color(mut self, color: BadgeColor) -> Self {
        self.color = color;
        self
    }

    /// A disabled one is gray whatever its color.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// One of the common words, in IdeBundle's text for it.
    fn common(key: &str, text: &'static str, color: BadgeColor, cx: &App) -> Self {
        Self::new(ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or(text.into())).color(color)
    }

    /// `Badge.new`: "New".
    pub fn new_badge(cx: &App) -> Self {
        Self::common("badge.text.new", "New", BadgeColor::Blue, cx)
    }

    /// `Badge.alpha`.
    pub fn alpha(cx: &App) -> Self {
        Self::common("badge.text.alpha", "Alpha", BadgeColor::GreenSecondary, cx)
    }

    /// `Badge.beta`.
    pub fn beta(cx: &App) -> Self {
        Self::common("badge.text.beta", "Beta", BadgeColor::PurpleSecondary, cx)
    }

    /// `Badge.trial`.
    pub fn trial(cx: &App) -> Self {
        Self::common("badge.text.trial", "Trial", BadgeColor::GreenSecondary, cx)
    }

    /// `Badge.free`.
    pub fn free(cx: &App) -> Self {
        Self::common("badge.text.free", "Free", BadgeColor::Green, cx)
    }

    /// `getIconWidth`, by the toolkit's font metrics, which have no fractional ones.
    pub fn width(&self, window: &impl TextSource, cx: &App) -> f32 {
        let theme = cx.theme();
        let (font, size) = (crate::fonts::ui_font(&theme.ui_font_family), crate::fonts::small_font_size(theme.ui_font_size));
        f32::from(integer_string_width(&self.text, &font, size, window)) + 2. * PADDING
    }
}

/// An icon where a component takes any (`Icon`): a file of an icon set, or a word in a pill.
#[derive(Clone, Debug, PartialEq)]
pub enum AnyIcon {
    File(SharedString),
    Badge(Badge),
}

impl AnyIcon {
    pub fn size(&self, window: &impl TextSource, cx: &App) -> gpui::Size<f32> {
        match self {
            Self::File(path) => jolt_icons::size(path).map_or(gpui::size(16., 16.), |(width, height)| gpui::size(width, height)),
            Self::Badge(badge) => gpui::size(badge.width(window, cx), HEIGHT),
        }
    }

    /// As large as it is, for a component that is disabled or not.
    pub fn draw(&self, disabled: bool) -> AnyElement {
        match self {
            Self::File(path) => {
                let (width, height) = jolt_icons::size(path).unwrap_or((16., 16.));
                crate::icon(path.clone()).area(px(width), px(height)).disabled(disabled).into_any_element()
            }
            Self::Badge(badge) => Badge { filter: disabled.then_some(Filter::Disabled), ..badge.clone() }.into_any_element(),
        }
    }

    /// In grays, as the rows of a list that is disabled have it.
    pub fn draw_desaturated(&self) -> AnyElement {
        match self {
            Self::File(path) => {
                let (width, height) = jolt_icons::size(path).unwrap_or((16., 16.));
                crate::icon(path.clone()).area(px(width), px(height)).desaturated(true).into_any_element()
            }
            Self::Badge(badge) => Badge { filter: Some(Filter::Desaturated), ..badge.clone() }.into_any_element(),
        }
    }

    /// The same as [`draw`](Self::draw) by a component whose graphics have fractional metrics.
    pub(crate) fn draw_on_painter(&self, disabled: bool) -> AnyElement {
        match self {
            Self::File(_) => self.draw(disabled),
            Self::Badge(badge) => Self::Badge(Badge { on_painter: true, ..badge.clone() }).draw(disabled),
        }
    }
}

impl From<Badge> for AnyIcon {
    fn from(badge: Badge) -> Self {
        Self::Badge(badge)
    }
}

impl From<SharedString> for AnyIcon {
    fn from(path: SharedString) -> Self {
        Self::File(path)
    }
}

impl From<&'static str> for AnyIcon {
    fn from(path: &'static str) -> Self {
        Self::File(path.into())
    }
}

impl RenderOnce for Badge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let width = self.width(window, cx);
        let theme = cx.theme();
        let (name, foreground, background) = match self.enabled {
            true => self.color.keys(),
            false => ("disabled", (0xB5B7BD, 0x8B8E94), (0x73767C, 0xB5B7BD)),
        };
        let color = |part: &str, (light, dark): (u32, u32)| {
            let color = theme.color_or(&format!("Badge.{name}{part}"), if theme.is_dark() { dark } else { light });
            match self.filter {
                None => color,
                Some(Filter::Disabled) => crate::color_util::grayed(color, theme),
                Some(Filter::Desaturated) => crate::color_util::desaturated(color),
            }
        };
        let size = crate::fonts::small_font_size(theme.ui_font_size);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        let baseline = (HEIGHT as i32 + metrics.ascent - metrics.descent) / 2;
        // `drawString` on graphics without a hint for fractional metrics, whatever component it is on.
        let font = match self.on_painter {
            true => crate::fonts::painter_font(&theme.ui_font_family),
            false => crate::fonts::integer_ui_font(&theme.ui_font_family),
        };
        let text = text_at(self.text, PADDING, baseline, size, color("Foreground", foreground), cx).font(font);
        div().flex_none().relative().w(px(width)).h(px(HEIGHT)).rounded(px(HEIGHT / 2.)).bg(color("Background", background)).child(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The themes that Jolt comes with say every color themselves, half of them see-through.
    #[gpui::test]
    fn the_themes_have_every_color(cx: &mut gpui::TestAppContext) {
        for name in ["Islands Light", "Islands Dark"] {
            cx.update(|cx| {
                crate::init(name, cx).expect("the theme");
                let colors = BadgeColor::ALL.map(|color| color.keys().0);
                for key in colors.into_iter().chain(["disabled"]) {
                    for part in ["Foreground", "Background"] {
                        assert!(cx.theme().color_opt(&format!("Badge.{key}{part}")).is_some(), "{name} lacks Badge.{key}{part}");
                    }
                }
            });
        }
    }
}
