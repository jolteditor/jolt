// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/EditorNotificationPanel.java
// - platform/platform-api/src/com/intellij/ui/InplaceButton.java
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/FileLevelIntentionComponent.java (the gear)
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt (EditorNotificationPanelWrapper)
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.Banner, CurrentTheme.Editor.Notification)

//! A banner over an editor (`EditorNotificationPanel`), in the rounded frame the Islands themes
//! give it: an icon and a text on the status's background, links and a close button.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClickEvent, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement, Pixels, Point, RenderOnce,
    SharedString, Styled, Window, canvas, div, point, prelude::*, px,
};

use crate::current_theme::editor_tabs;
use crate::help_tooltip::HelpTooltip;
use crate::hyperlink_label::HyperlinkLabel;
use crate::list_popup::{ListEntry, PopupChain};
use crate::selectable_text::{Selectable, SelectableKind};
use crate::text_metrics::{java_advances_width, java_string_width};
use crate::wrapped_text::{self, Run, WrappedText};
use crate::{ActiveTheme, FontMetrics, Insets, Theme, icon};

/// The icons' size.
const ICON: f32 = 16.;
/// `myTextLabel.setIconTextGap`.
const ICON_TEXT_GAP: f32 = 8.;
/// The label's border on the right.
const LABEL_RIGHT: f32 = 20.;
/// `HorizontalLayout`'s gap between the links, and in the close button's panel, whose border on
/// the left is as wide.
const LINKS_GAP: f32 = 16.;

/// `EditorNotificationPanel.Status`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Info,
    /// Information that needs less emphasis.
    InfoMuted,
    Success,
    Warning,
    Error,
    /// Says that something needs another edition of a product: information with a lock.
    Promo,
    /// Without an icon.
    NeutralMuted,
}

/// A banner's icon and colors.
pub(crate) struct Look {
    pub icon: Option<&'static str>,
    pub background: Hsla,
    pub border: Hsla,
}

impl Status {
    pub(crate) fn look(self, theme: &Theme) -> Look {
        let or = |key: &str, light: u32, dark: u32| theme.color_or(&format!("Banner.{key}"), if theme.is_dark() { dark } else { light });
        let info = || (or("infoBackground", 0xF5F8FE, 0x25324D), or("infoBorderColor", 0xC2D6FC, 0x35538F));
        let muted = |key: &str, usual: Hsla| theme.color_opt(&format!("Banner.{key}")).unwrap_or(usual);
        let (icon, (background, border)) = match self {
            Self::Info => (Some("expui/status/info.svg"), info()),
            Self::InfoMuted => {
                let (background, border) = info();
                (Some("expui/status/info.svg"), (muted("infoMutedBackground", background), muted("infoMutedBorderColor", border)))
            }
            Self::Success => (
                Some("expui/status/success.svg"),
                (or("successBackground", 0xF2FCF3, 0x253627), or("successBorderColor", 0xC5E5CC, 0x375239)),
            ),
            Self::Warning => (
                Some("expui/status/warning.svg"),
                (or("warningBackground", 0xFFFAEB, 0x3D3223), or("warningBorderColor", 0xFED277, 0x5E4D33)),
            ),
            Self::Error => {
                (Some("expui/status/error.svg"), (or("errorBackground", 0xFFF7F7, 0x402929), or("errorBorderColor", 0xFAD4D8, 0x5E3838)))
            }
            // `AllIcons.Ultimate.Lock`.
            Self::Promo => (Some("expui/ultimate/lock.svg"), info()),
            Self::NeutralMuted => {
                (None, (or("neutralMutedBackground", 0xF7F8F9, 0x26282C), or("neutralMutedBorderColor", 0xE9EAEE, 0x33353B)))
            }
        };
        Look { icon, background, border }
    }
}

type CloseHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct EditorNotificationPanel {
    id: SharedString,
    status: Status,
    text: SharedString,
    tabs_above: bool,
    /// Whether it is the first and the last banner over the editor.
    place: (bool, bool),
    /// The links at the right (`createActionLabel`).
    links: Vec<Link>,
    on_close: Option<CloseHandler>,
    gear: Option<Gear>,
    /// From edge to edge between two lines (`SEPARATOR_BORDER`), rather than in the Islands themes' frame.
    flat: bool,
}

/// The gear at the right (`myGearLabel`).
enum Gear {
    /// Opens its menu, given the menu's right edge and its top on the screen.
    Menu(Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>),
    /// Its menu isn't ported.
    Unported,
}

/// A link of a banner (`ActionHyperlinkLabel`).
struct Link {
    text: SharedString,
    /// `setToolTipText`.
    tooltip: Option<SharedString>,
    /// What it does, none when it isn't ported.
    handler: Option<CloseHandler>,
}

impl EditorNotificationPanel {
    /// A banner as wide as its parent.
    pub fn new(id: impl Into<SharedString>, status: Status, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            status,
            text: text.into(),
            tabs_above: true,
            place: (true, true),
            links: Vec::new(),
            on_close: None,
            gear: None,
            flat: false,
        }
    }

    /// Whether the tab row is right above the banner (`UISettings.editorTabPlacement`).
    pub fn tabs_above(mut self, above: bool) -> Self {
        self.tabs_above = above;
        self
    }

    /// Whether it is the first and the last of the banners over the editor.
    pub fn place(mut self, first: bool, last: bool) -> Self {
        self.place = (first, last);
        self
    }

    /// `createActionLabel`: a link at the right.
    pub fn link(mut self, text: impl Into<SharedString>, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.links.push(Link { text: text.into(), tooltip: None, handler: Some(Box::new(handler)) });
        self
    }

    /// The same with a tooltip.
    pub fn link_with_tooltip(
        mut self,
        text: impl Into<SharedString>,
        tooltip: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.links.push(Link { text: text.into(), tooltip: Some(tooltip.into()), handler: Some(Box::new(handler)) });
        self
    }

    /// One in a comparison (`DiffUtil.wrapEditorNotificationBorders`): from edge to edge between two lines.
    pub fn flat(mut self) -> Self {
        self.flat = true;
        self
    }

    /// A link whose action isn't ported.
    pub fn unported_link(mut self, text: impl Into<SharedString>) -> Self {
        self.links.push(Link { text: text.into(), tooltip: None, handler: None });
        self
    }

    /// The gear at the right with a menu that isn't ported (`FileLevelIntentionComponent`).
    pub fn unported_gear(mut self) -> Self {
        self.gear = Some(Gear::Unported);
        self
    }

    /// A gear at the right with a menu, in groups if an entry has one, as [`PopupChain::open_groups`] shows it.
    pub fn gear(
        mut self,
        entries: impl Fn(Option<&str>, &App) -> Vec<ListEntry> + 'static,
        perform: impl Fn(SharedString, &mut App) + 'static,
    ) -> Self {
        let (entries, perform) = (Rc::new(entries), Rc::new(perform));
        self.gear = Some(Gear::Menu(Rc::new(move |corner: Point<Pixels>, window: &mut Window, cx: &mut App| {
            let (entries, perform) = (entries.clone(), perform.clone());
            let origin = move |size: gpui::Size<f32>, _: &App| point(corner.x - px(size.width), corner.y);
            let entries = move |group: Option<&str>, cx: &App| entries(group, cx);
            PopupChain::open_groups_at(None, entries, origin, window, move |id, cx| perform(id, cx), cx);
        })));
        self
    }

    /// The first link and what it does, for the list of what can be done at the caret (`MyIntentionAction`).
    pub fn first_action(self) -> Option<(SharedString, impl Fn(&mut Window, &mut App) + 'static)> {
        let Link { text, handler, .. } = self.links.into_iter().next()?;
        let handler = handler?;
        Some((text, move |window: &mut Window, cx: &mut App| handler(&ClickEvent::default(), window, cx)))
    }

    /// `setCloseAction`.
    pub fn on_close(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for EditorNotificationPanel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let Look { icon: image, background, border } = self.status.look(theme);
        let foreground = theme.color_or("Banner.foreground", if theme.is_dark() { 0xDFE1E5 } else { 0x000000 });
        let compact = theme.is_compact();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        // The wrapper's border (`EditorNotificationPanelWrapper.configure`).
        let (first, last) = self.place;
        let flat = self.flat;
        let top = match (first, self.tabs_above) {
            // The `SideBorder`.
            _ if flat => 1.,
            (true, true) => 1.,
            (true, false) => 7.,
            (false, _) => 4.,
        };
        let side = match flat {
            true => 0.,
            false => 13. - if compact { 2. } else { 0. },
        };
        let bottom = if last || flat { 1. } else { 4. };
        // The panel's own (`JBUI.CurrentTheme.Editor.Notification.borderInsets`).
        let insets = theme.insets("Editor.Notification.borderInsets", Insets::new(10, 12, 10, 12));
        let row = (metrics.height as f32).max(ICON);
        let height = top + f32::from(insets.top) + row + f32::from(insets.bottom) + bottom;
        let frame_x = f32::from(editor_tabs::pill_h_offset(theme, false) + editor_tabs::FIRST_TAB_OFFSET);
        let frame_y = top - 1.;
        let arc = theme.int("Banner.arc", 12) as f32;
        let left = side + f32::from(insets.left);
        let right = side + f32::from(insets.right);
        let text_x = left + image.map_or(0., |_| ICON + ICON_TEXT_GAP);
        // `myLastPanel`: the gear's label, which is empty without one, and the button.
        let gear_width = if self.gear.is_some() { ICON } else { 0. };
        let close_width = match (self.on_close.is_some(), self.gear.is_some()) {
            (true, _) => 2. * LINKS_GAP + ICON + gear_width,
            (false, true) => LINKS_GAP + ICON,
            (false, false) => 0.,
        };
        // The links (`ActionHyperlinkLabel`), against the close button's panel.
        let widths: Vec<f32> = self.links.iter().map(|link| HyperlinkLabel::width(&link.text, window, cx)).collect();
        let mut link_right = right + close_width;
        let mut link_elements = Vec::new();
        for (index, (Link { text, tooltip, handler }, width)) in self.links.into_iter().zip(&widths).enumerate().rev() {
            let link = HyperlinkLabel::new(SharedString::from(format!("{}-link-{index}", self.id)), text);
            let link = match handler {
                Some(handler) => link.on_click(handler).into_any_element(),
                None => crate::unported::wrap(link, true),
            };
            let link = match tooltip {
                Some(tooltip) => {
                    let id = SharedString::from(format!("{}-link-{index}-tooltip", self.id));
                    let owner = div().id(id.clone()).w(px(*width)).h(px(metrics.height as f32)).child(link);
                    HelpTooltip::by_place(move |_, _| Some(tooltip.clone())).wrap(owner, id).into_any_element()
                }
                None => link,
            };
            link_elements.push(div().absolute().right(px(link_right)).top(px(top + f32::from(insets.top))).child(link));
            link_right += width + LINKS_GAP;
        }
        let links = close_width + widths.iter().sum::<f32>() + LINKS_GAP * widths.len().saturating_sub(1) as f32;
        let row_y = top + f32::from(insets.top);
        let icon_y = row_y + ((row - ICON) / 2.).floor();

        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let needed = java_string_width(&self.text, &font, theme.ui_font_size, window);
        // The label's width, as last laid out (`componentResized`).
        let id = self.id.clone();
        let width = window.use_keyed_state(SharedString::from(format!("{id}-width")), cx, |_, _| Rc::new(Cell::new(px(f32::MAX))));
        let width = width.read(cx).clone();
        let font_size = cx.theme().ui_font_size;
        let truncated = needed > width.get();
        // `JBLabel.paint`: up to a character before where the dots start, not in the middle of one.
        let shown = truncated.then(|| {
            const ELLIPSIS: &str = "...";
            let dots = java_string_width(ELLIPSIS, &font, font_size, window);
            let mut ends: Vec<Pixels> = vec![px(0.)];
            for ch in self.text.chars() {
                let advance = java_advances_width(ch.encode_utf8(&mut [0; 4]), &font, font_size, window);
                ends.push(*ends.last().expect("the start") + advance);
            }
            let room = width.get() - dots;
            let closest = (0..ends.len()).min_by_key(|at| (ends[*at] - room).abs()).unwrap_or(0);
            let end = (ends[closest.saturating_sub(1)] + px(0.5)).floor();
            let dots = wrapped_text::text_at(ELLIPSIS, font.clone(), foreground, font_size, end.into(), metrics.ascent, cx);
            (end, dots)
        });
        let frame = |outset: f32| {
            div()
                .absolute()
                .left(px(frame_x))
                .top(px(frame_y))
                .right(px(frame_x))
                .h(px(height - frame_y - (bottom - 1.)))
                .rounded(px(arc / 2. + outset))
        };
        // The panel is as wide as its pane, which only a frame tells.
        let measure = move |area: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            let before = width.replace(area.size.width);
            if (needed > before) != (needed > area.size.width) || needed > before && before != area.size.width {
                window.on_next_frame(|window, _| window.refresh());
            }
        };
        let run = Run::new(self.text.clone(), font.clone(), foreground);
        let text = WrappedText::new(vec![run], f32::from(needed) + 1., font_size);
        let text = text.selectable(Selectable::new(SharedString::from(format!("{id}-selection")), SelectableKind::Label));
        let mut label = div()
            .id(SharedString::from(format!("{id}-text")))
            .absolute()
            .left(px(text_x))
            .top(px(row_y + (metrics.label_baseline(0, row as i32) - metrics.ascent) as f32))
            .right(px(right + links + LABEL_RIGHT))
            .h(px(metrics.height as f32))
            .overflow_hidden()
            .child(canvas(measure, |_, _, _, _| {}).absolute().size_full())
            .child(div().h_full().overflow_hidden().when_some(shown.as_ref(), |text, (end, _)| text.w(*end)).child(text))
            .children(shown.map(|(_, dots)| dots));
        // `updateTextLabelTooltip`.
        if truncated {
            label = HelpTooltip::new(self.text.clone()).install_on(label, SharedString::from(format!("{id}-text")), window, cx);
        }
        let close = self.on_close.map(|handler| {
            let id = SharedString::from(format!("{id}-close"));
            let button = div()
                .id(id.clone())
                .absolute()
                .right(px(right))
                .top(px(row_y))
                .w(px(ICON))
                .h(px(row))
                .flex()
                .items_start()
                .cursor_pointer()
                .child(icon("expui/general/close.svg"))
                .on_click(move |event, window, cx| {
                    if !crate::press::is_close_click(event) {
                        handler(event, window, cx)
                    }
                });
            HelpTooltip::new("Close").install_on(button, id, window, cx)
        });
        let gear = self.gear.map(|gear| {
            let gear_right = right + close_width - LINKS_GAP - ICON;
            let image = icon("expui/general/settings.svg");
            let Gear::Menu(open) = gear else {
                return div().absolute().right(px(gear_right)).top(px(icon_y)).child(crate::unported::wrap(image, true)).into_any_element();
            };
            let area = Rc::new(Cell::new(Bounds::default()));
            let measured = area.clone();
            // The label is as high as the row. The menu ends where the gear does, the banner's height below the label's top.
            let below = px(f32::from(insets.top) + row + f32::from(insets.bottom));
            div()
                .id(SharedString::from(format!("{id}-gear")))
                .absolute()
                .right(px(gear_right))
                .top(px(row_y))
                .w(px(ICON))
                .h(px(row))
                .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().size_full())
                .child(div().absolute().left_0().top(px(icon_y - row_y)).child(image))
                .on_click(move |_, window, cx| {
                    let corner = area.get().top_right() + point(px(0.), below);
                    open(window.bounds().origin + corner, window, cx);
                })
                .into_any_element()
        });
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(height))
            .overflow_hidden()
            .font(font)
            .text_size(cx.theme().ui_font_size)
            .map(|panel| match flat {
                true => panel
                    .bg(background)
                    .child(div().absolute().top_0().left_0().w_full().h(px(1.)).bg(border))
                    .child(div().absolute().bottom_0().left_0().w_full().h(px(1.)).bg(border)),
                // `RectanglePainter2D` with a centered stroke: the fill goes to the outline's edge.
                false => panel.child(frame(1.).bg(background)).child(frame(0.5).border_1().border_color(border)),
            })
            .children(image.map(|image| div().absolute().left(px(left)).top(px(icon_y)).child(icon(image))))
            .child(label)
            .children(link_elements)
            .children(gear)
            .children(close)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext};

    use super::*;
    use crate::list_popup::ListItem;

    const WIDTH: f32 = 500.;

    struct Host(Rc<Cell<bool>>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let chosen = self.0.clone();
            let entries = |_: Option<&str>, _: &App| vec![ListEntry::Item(ListItem::new("disable", "Disable inspection"))];
            let panel = EditorNotificationPanel::new("banner", Status::Warning, "Wrong encoding");
            div().w(px(WIDTH)).child(panel.gear(entries, move |id, _| chosen.set(id == "disable")).on_close(|_, _, _| {}))
        }
    }

    #[gpui::test]
    fn the_gears_menu_ends_where_the_gear_does(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let chosen = Rc::new(Cell::new(false));
        let (_, mut cx) = cx.add_window_view(|_, _| Host(chosen.clone()));
        cx.run_until_parked();
        // From the right: the frame's and the panel's border, the cross, and the gap to the gear.
        let gear_right = WIDTH - 13. - 12. - ICON - LINKS_GAP;
        cx.simulate_click(point(px(gear_right - 8.), px(20.)), Modifiers::default());
        cx.run_until_parked();
        let origin = cx.update(|window, _| window.bounds().origin);
        let own = cx.update(|window, _| window.window_handle().window_id());
        let menu = cx.windows().into_iter().find(|window| window.window_id() != own).expect("the menu");
        let shown = menu.update(&mut cx, |_, window, _| window.bounds()).expect("the menu's window");
        // One with a border is shown further up and left by it.
        let at = point(origin.x + px(gear_right), origin.y);
        let expected = cx.update(|_, cx| crate::popup_window::shown_at(at, crate::popup_window::default_content_border(cx)));
        assert_eq!(shown.right(), expected.x);
        let mut menu = VisualTestContext::from_window(menu, &cx);
        menu.simulate_click(point(px(40.), shown.size.height / 2.), Modifiers::default());
        menu.run_until_parked();
        assert!(chosen.get());
    }
}
