// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/TabInfo.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt (TitleAction)
// - platform/platform-api/src/com/intellij/ui/tabs/impl/TabLabel.kt (repaintAttraction)

//! A tab and what comes with it.

use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, ClickEvent, FocusHandle, FontWeight, Hsla, ParentElement as _, Pixels, SharedString, Size, Styled as _,
    WeakFocusHandle, Window, div, px,
};

use crate::ActiveTheme as _;
use crate::action_toolbar::ActionToolbar;
use crate::badge::AnyIcon;
use crate::colored_text::{CellFont, Fragment};
use crate::current_theme::window as window_theme;
use crate::text_metrics::{FontMetrics, centered, java_string_width};

pub(super) type MakeToolbar = Rc<dyn Fn(&mut Window, &mut App) -> ActionToolbar>;
pub(super) type OnPress = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A small button on a tab (`TabInfo.setTabLabelActions`).
#[derive(Clone)]
pub struct TabAction {
    pub(super) text: SharedString,
    pub(super) icon: SharedString,
    pub(super) hovered_icon: Option<SharedString>,
    pub(super) on_press: OnPress,
}

impl TabAction {
    /// `text` is its tooltip.
    pub fn new(
        text: impl Into<SharedString>,
        icon: impl Into<SharedString>,
        on_press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { text: text.into(), icon: icon.into(), hovered_icon: None, on_press: Rc::new(on_press) }
    }

    pub fn hovered_icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.hovered_icon = Some(icon.into());
        self
    }
}

/// A component beside the tabs or their content, with the size that it prefers. It is drawn in the room that it gets.
#[derive(Clone)]
pub struct SideComponent {
    pub(super) size: Size<f32>,
    pub(super) draw: Rc<dyn Fn(Size<f32>, &mut Window, &mut App) -> AnyElement>,
}

impl SideComponent {
    pub fn new(size: Size<f32>, draw: impl Fn(Size<f32>, &mut Window, &mut App) -> AnyElement + 'static) -> Self {
        Self { size, draw: Rc::new(draw) }
    }
}

/// What stands before the tabs (`JBTabs.setTitleProducer`).
#[derive(Clone)]
pub struct TabsTitle {
    icon: AnyIcon,
    text: SharedString,
}

impl TabsTitle {
    /// `SingleHeightTabs.UNSCALED_PREF_HEIGHT`.
    const HEIGHT: f32 = 28.;
    /// `TitleAction.label`: left and right of it, and `JLabel.getIconTextGap`.
    const BORDER: (f32, f32) = (5., 6.);
    const ICON_GAP: f32 = 4.;

    pub fn new(icon: impl Into<AnyIcon>, text: impl Into<SharedString>) -> Self {
        Self { icon: icon.into(), text: text.into() }
    }

    fn metrics(cx: &App) -> FontMetrics {
        CellFont::label(cx.theme().ui_font_size, cx).metrics(FontWeight::NORMAL, cx)
    }

    pub(super) fn size(&self, window: &Window, cx: &App) -> Size<f32> {
        let theme = cx.theme();
        let text = java_string_width(&self.text, &crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window);
        let width = Self::BORDER.0 + self.icon.size(window, cx).width + Self::ICON_GAP + f32::from(text) + Self::BORDER.1;
        gpui::size(width, Self::HEIGHT)
    }

    /// `SwingUtilities.layoutCompoundLabel`: the icon and the text, each in the middle.
    pub(super) fn draw(&self, window: &Window, cx: &App) -> gpui::Div {
        let (theme, metrics, icon) = (cx.theme(), Self::metrics(cx), self.icon.size(window, cx));
        let tallest = icon.height.max(metrics.height as f32);
        let top = centered(Self::HEIGHT, tallest);
        let baseline = metrics.label_baseline(top as i32, tallest as i32);
        let part = |left: f32, top: Pixels| div().absolute().left(px(left)).top(top);
        let text = part(Self::BORDER.0 + icon.width + Self::ICON_GAP, metrics.top_for_baseline(baseline)).h(metrics.line_height());
        let text = text.line_height(metrics.line_height()).text_size(theme.ui_font_size).text_color(window_theme::foreground(theme));
        div()
            .relative()
            .h(px(Self::HEIGHT))
            .child(part(Self::BORDER.0, px(top + centered(tallest, icon.height))).child(self.icon.draw(false)))
            .child(text.whitespace_nowrap().child(self.text.clone()))
    }
}

/// `TabInfo`.
#[derive(Clone)]
pub struct TabInfo {
    pub(super) id: SharedString,
    /// Each piece, and whether it has a color of its own.
    pub(super) text: Vec<(Fragment, bool)>,
    pub(super) icon: Option<AnyIcon>,
    pub(super) icon_at_end: bool,
    pub(super) tooltip: Option<SharedString>,
    pub(super) color: Option<Hsla>,
    pub(super) enabled: bool,
    pub(super) hidden: bool,
    pub(super) pinned: bool,
    pub(super) detachable: bool,
    pub(super) actions: Vec<TabAction>,
    pub(super) toolbar: Option<MakeToolbar>,
    pub(super) side: Option<SideComponent>,
    pub(super) fore_side: Option<SideComponent>,
    pub(super) content: Option<AnyView>,
    pub(super) focus: Option<FocusHandle>,
    pub(super) last_focus: Option<WeakFocusHandle>,
    pub(super) alert_icon: Option<SharedString>,
    pub(super) alert: Option<Alert>,
}

impl TabInfo {
    pub fn new(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: vec![(Fragment::new(text, gpui::transparent_black()), false)],
            icon: None,
            icon_at_end: false,
            tooltip: None,
            color: None,
            enabled: true,
            hidden: false,
            pinned: false,
            detachable: false,
            actions: vec![],
            toolbar: None,
            side: None,
            fore_side: None,
            content: None,
            focus: None,
            last_focus: None,
            alert_icon: None,
            alert: None,
        }
    }

    pub fn id(&self) -> &SharedString {
        &self.id
    }

    pub fn text(&self) -> String {
        self.text.iter().map(|(piece, _)| piece.text.as_ref()).collect()
    }

    /// `setText`: another text, in the tab's color.
    pub fn with_text(mut self, text: impl Into<SharedString>) -> Self {
        self.text = vec![(Fragment::new(text, gpui::transparent_black()), false)];
        self
    }

    /// `append`: more text after it, with a look and a color of its own.
    pub fn append(mut self, piece: Fragment) -> Self {
        self.text.push((piece, true));
        self
    }

    /// `setDefaultForeground`: the color of its text.
    pub fn foreground(mut self, color: Hsla) -> Self {
        for (piece, is_own) in &mut self.text {
            (piece.color, *is_own) = (color, true);
        }
        self
    }

    /// A file of an icon set, or a [`Badge`](crate::badge::Badge).
    pub fn icon(mut self, icon: impl Into<AnyIcon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// The icon after the text, as badges have it (`SimpleColoredComponent.setIconOnTheRight`).
    pub fn icon_at_end(mut self) -> Self {
        self.icon_at_end = true;
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// `setTabColor`: a color under it.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// `JBTabsImpl.PINNED`: it stays before those that aren't pinned.
    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    /// `setDragOutDelegate`: it can be dragged out of the tabs, which tell of it.
    pub fn detachable(mut self) -> Self {
        self.detachable = true;
        self
    }

    /// `setTabLabelActions`: another small button on it. The last one is also in the list of hidden tabs, where it closes the tab.
    pub fn action(mut self, action: TabAction) -> Self {
        self.actions.push(action);
        self
    }

    /// `setActions`: a toolbar beside the tabs, or beside the content, while it is selected.
    pub fn toolbar(mut self, toolbar: impl Fn(&mut Window, &mut App) -> ActionToolbar + 'static) -> Self {
        self.toolbar = Some(Rc::new(toolbar));
        self
    }

    /// `setSideComponent`: a component after the toolbar.
    pub fn side(mut self, side: SideComponent) -> Self {
        self.side = Some(side);
        self
    }

    /// `setForeSideComponent`: one before the tabs.
    pub fn fore_side(mut self, side: SideComponent) -> Self {
        self.fore_side = Some(side);
        self
    }

    /// What it shows while it is selected.
    pub fn content(mut self, content: impl Into<AnyView>) -> Self {
        self.content = Some(content.into());
        self
    }

    /// `setPreferredFocusableComponent`: what the focus goes to as it is selected.
    pub fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// `setAlertIcon`: the mark that blinks for an alert.
    pub fn alert_icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.alert_icon = Some(icon.into());
        self
    }
}

/// A mark at a tab that asks for attention: it blinks for a while, then stays (`TabLabel.repaintAttraction`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Alert {
    pub is_shown: bool,
    blinks: u32,
    is_requested: bool,
}

impl Alert {
    const FIRST_BLINKS: u32 = 5;
    const MORE_BLINKS: u32 = Self::FIRST_BLINKS + 2;

    pub fn new() -> Self {
        Self { is_shown: true, blinks: 0, is_requested: true }
    }

    /// `fireAlert` while it still shows: it blinks once more.
    pub fn repeat(&mut self) {
        self.is_requested = true;
    }

    pub fn tick(&mut self) {
        if self.blinks < Self::FIRST_BLINKS && self.is_requested {
            self.is_shown = !self.is_shown;
            self.blinks += 1;
            self.is_requested = self.blinks < Self::FIRST_BLINKS;
        } else if self.blinks < Self::MORE_BLINKS && self.is_requested {
            self.is_shown = !self.is_shown;
            self.blinks += 1;
            if self.blinks == Self::MORE_BLINKS {
                (self.blinks, self.is_requested) = (Self::FIRST_BLINKS, false);
            }
        } else {
            self.is_shown = true;
        }
    }

    /// Whether it still changes by itself.
    pub fn is_blinking(&self) -> bool {
        self.is_requested || !self.is_shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alert_blinks_and_stays() {
        let mut alert = Alert::new();
        let ticks = |count: usize, alert: &mut Alert| {
            let tick = |_| {
                alert.tick();
                alert.is_shown
            };
            (0..count).map(tick).collect::<Vec<_>>()
        };
        assert_eq!(ticks(6, &mut alert), [false, true, false, true, false, true]);
        assert!(!alert.is_blinking());
        alert.repeat();
        assert!(alert.is_blinking());
        assert_eq!(ticks(4, &mut alert), [false, true, true, true]);
        assert!(!alert.is_blinking());
    }
}
