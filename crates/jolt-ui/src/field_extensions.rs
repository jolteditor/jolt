// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/TextFieldWithPopupHandlerUI.java
//   (updateIconsLayout, IconHolder.setIcon, paintHolder, SearchExtension, ClearExtension)
// - platform/platform-api/src/com/intellij/ui/components/fields/ExtendableTextComponent.java (Extension)
// - platform/platform-api/src/com/intellij/ui/SearchTextField.java (JTextField.Search.Gap)

//! A text field's extensions (`ExtendableTextComponent.Extension`): icons before or after the
//! text, such as a search field's magnifier, its clear button, or a browse button. The layout
//! puts each in a holder at the margin's edge, moves the text area's margin past it and its gap,
//! and centers the icon in the holder.

use std::rc::Rc;

use gpui::{App, Edges, Pixels, SharedString, Window, px};

pub(crate) type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// An icon's size.
const ICON_SIZE: f32 = 16.;
/// `IconHolder.setIcon`: the New UI's inset of 1 around the icon...
const ICON_INSET: f32 = 1.;
/// ...and a focusable extension's room for its focus border (`DarculaUIUtil.LW` on each side).
const FOCUS_BORDER: f32 = 1.;

/// `AllIcons.Actions.CloseHovered`.
const CLOSE_HOVERED: &str = "expui/general/closeSmallHovered.svg";

/// `ActionToolbar.DEFAULT_MINIMUM_BUTTON_SIZE`.
const TOGGLE_SIZE: f32 = 22.;

#[derive(Clone)]
pub struct Extension {
    /// The icon, none when the extension shows nothing (a clear button over an empty field).
    pub icon: Option<SharedString>,
    /// The icon under the mouse.
    pub hovered_icon: Option<SharedString>,
    pub before_text: bool,
    pub focusable: bool,
    /// `getIconGap`: between the icon and the text area.
    pub gap: f32,
    /// `getAfterIconOffset`: past the gap, for an icon before the text.
    pub after_icon_offset: f32,
    pub on_click: Option<ClickHandler>,
    /// Text drawn as its icon (`TextIcon`), with that icon's size, in place of `icon`.
    pub text_icon: Option<(crate::text_icon::TextIcon, gpui::Size<f32>)>,
    /// A toggle action's button (`ExtendableTextField`'s right actions), on or off.
    pub toggle: Option<Toggle>,
    /// A view drawn as its icon, in place of `icon`: an animated one.
    pub view: Option<gpui::AnyView>,
    /// `getTooltip`, over the icon.
    pub tooltip: Option<crate::help_tooltip::HelpTooltip>,
}

/// A toggle in the field, with its tooltip.
#[derive(Clone)]
pub struct Toggle {
    pub selected: bool,
    pub tooltip: crate::help_tooltip::HelpTooltip,
}

impl Extension {
    /// One with everything as in the interface, and nothing to show yet.
    pub(crate) fn plain() -> Self {
        Self {
            icon: None,
            hovered_icon: None,
            before_text: false,
            focusable: false,
            gap: 5.,
            after_icon_offset: 0.,
            on_click: None,
            text_icon: None,
            toggle: None,
            view: None,
            tooltip: None,
        }
    }

    /// `SearchExtension`: the magnifier before the text, with the history arrow when the field
    /// keeps a history (`AllIcons.Actions.SearchWithHistory`); `getSearchIconGap` (2) and
    /// `SearchTextField`'s `JTextField.Search.Gap` (4) after it. It isn't an action: a press on it is the field's
    /// ([`crate::search_history`]), so it has no look under the mouse.
    pub fn search(history: bool) -> Self {
        let icon: SharedString = if history { "expui/inline/searchHistory.svg".into() } else { "expui/general/search.svg".into() };
        Self {
            icon: Some(icon.clone()),
            hovered_icon: Some(icon),
            before_text: true,
            focusable: false,
            gap: 2.,
            after_icon_offset: 4.,
            on_click: None,
            text_icon: None,
            toggle: None,
            view: None,
            tooltip: None,
        }
    }

    /// `ClearExtension`: `AllIcons.Actions.Close` after the text while the field has text
    /// (`getClearIcon`), `getClearIconGap` (2) before it.
    pub fn clear(has_text: bool, on_click: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            icon: has_text.then(|| "expui/general/closeSmall.svg".into()),
            hovered_icon: has_text.then(|| CLOSE_HOVERED.into()),
            before_text: false,
            focusable: false,
            gap: 2.,
            after_icon_offset: 0.,
            on_click: Some(Rc::new(on_click)),
            text_icon: None,
            toggle: None,
            view: None,
            tooltip: None,
        }
    }

    /// An extension of `Extension.create` (a browse button, say): after the text, focusable, with
    /// the default gap (5).
    pub fn button(icon: impl Into<SharedString>) -> Self {
        let icon = icon.into();
        Self {
            icon: Some(icon.clone()),
            hovered_icon: Some(icon),
            before_text: false,
            focusable: true,
            gap: 5.,
            after_icon_offset: 0.,
            on_click: None,
            text_icon: None,
            toggle: None,
            view: None,
            tooltip: None,
        }
    }

    /// The button of a field for a path (`ComponentWithBrowseButton`), which does nothing without `on_click`.
    pub fn browse(tooltip: crate::help_tooltip::HelpTooltip, on_click: Option<impl Fn(&mut Window, &mut App) + 'static>) -> Self {
        let on_click = on_click.map(|on_click| Rc::new(on_click) as ClickHandler);
        Self { on_click, tooltip: Some(tooltip), ..Self::button("expui/inline/browse.svg") }
    }

    /// An icon after the text that runs `on_click` (`Extension.create(icon, hoverIcon, tooltip, action)`).
    pub fn action(
        icon: impl Into<SharedString>,
        tooltip: crate::help_tooltip::HelpTooltip,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self { focusable: false, on_click: Some(Rc::new(on_click)), tooltip: Some(tooltip), ..Self::button(icon) }
    }

    /// A toggle action after the text, as an action button.
    pub fn toggle(
        icon: impl Into<SharedString>,
        selected: bool,
        tooltip: crate::help_tooltip::HelpTooltip,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let button = Self::button(icon);
        Self { focusable: false, on_click: Some(Rc::new(on_click)), toggle: Some(Toggle { selected, tooltip }), ..button }
    }

    /// A text drawn as an icon after the text (`Extension { textIcon }`, as Search Everywhere's
    /// hint), `size` being the icon's size; with the default gap.
    pub fn text(icon: crate::text_icon::TextIcon, size: gpui::Size<f32>) -> Self {
        Self {
            icon: None,
            hovered_icon: None,
            before_text: false,
            focusable: false,
            gap: 5.,
            after_icon_offset: 0.,
            on_click: None,
            text_icon: Some((icon, size)),
            toggle: None,
            view: None,
            tooltip: None,
        }
    }

    /// A view the size of an icon after the text, such as a spinning icon.
    pub fn view(view: impl Into<gpui::AnyView>) -> Self {
        Self { focusable: false, view: Some(view.into()), ..Self::button("") }
    }

    /// `IconHolder.setIcon`: the icon, its inset and a focusable extension's focus border, across.
    pub fn holder_size(&self) -> f32 {
        self.holder_extent().0
    }

    /// The holder's width and height: a text icon's own size with the inset, else a square.
    pub fn holder_extent(&self) -> (f32, f32) {
        if let Some((_, size)) = &self.text_icon {
            return (size.width + 2. * ICON_INSET, size.height + 2. * ICON_INSET);
        }
        if self.toggle.is_some() {
            return (TOGGLE_SIZE, TOGGLE_SIZE);
        }
        let side = match self.icon {
            None => 0.,
            Some(_) => ICON_SIZE + 2. * ICON_INSET + if self.focusable { 2. * FOCUS_BORDER } else { 0. },
        };
        (side, side)
    }
}

/// Where an extension's holder sits in the field, and its icon in that.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Holder {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub height: f32,
    pub icon_x: f32,
    pub icon_y: f32,
}

/// The text area's margins from the field's edges (insets included), and the holders, in the
/// extensions' order.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub text_left: f32,
    pub text_right: f32,
    pub holders: Vec<Holder>,
}

/// `updateIconsLayout` for a field `width` by `height` with `insets` all around and the UI's
/// default `margins`: each holder at the edge of what is left, the text area's margin growing by
/// it, its gap and, before the text, its offset; centered in the height inside the margins
/// (halves as integers), the icon centered in it (`paintHolder`).
pub fn layout(width: f32, height: f32, insets: f32, margins: Edges<Pixels>, extensions: &[Extension]) -> Layout {
    layout_in(width, height, (insets, insets), margins, extensions)
}

/// [`layout`] for a border whose insets at the sides aren't those above and below.
pub fn layout_in(width: f32, height: f32, (insets, inset_y): (f32, f32), margins: Edges<Pixels>, extensions: &[Extension]) -> Layout {
    let (margin_top, margin_bottom) = (f32::from(margins.top), f32::from(margins.bottom));
    let mut margin_left = f32::from(margins.left);
    let mut margin_right = f32::from(margins.right);
    let mut bounds_x = insets + margin_left;
    let mut bounds_width = width - 2. * insets - margin_left - margin_right;
    let bounds_y = inset_y + margin_top;
    let bounds_height = height - 2. * inset_y - margin_top - margin_bottom;
    let half = |value: f32| ((value as i32) / 2) as f32;
    let mut holders = Vec::new();
    for extension in extensions {
        let (size, height) = extension.holder_extent();
        let x = if extension.before_text {
            let x = bounds_x;
            let room = size + extension.gap + extension.after_icon_offset;
            bounds_x += room;
            bounds_width -= room;
            margin_left += room;
            x
        } else {
            let x = bounds_x + bounds_width - size;
            let room = size + extension.gap;
            bounds_width -= room;
            margin_right += room;
            x
        };
        let y = bounds_y + half(bounds_height - height);
        let (icon_w, icon_h) = extension.text_icon.as_ref().map_or((ICON_SIZE, ICON_SIZE), |(_, size)| (size.width, size.height));
        holders.push(Holder { x, y, size, height, icon_x: x + half(size - icon_w), icon_y: y + half(height - icon_h) });
    }
    Layout { text_left: insets + margin_left, text_right: insets + margin_right, holders }
}

/// `paintHolder` for a toggle: the action button's background under the mouse, and
/// `SearchOption`'s while it is on.
#[derive(gpui::IntoElement)]
struct ToggleButton {
    id: gpui::ElementId,
    icon: SharedString,
    selected: bool,
    on_click: Option<ClickHandler>,
}

impl gpui::RenderOnce for ToggleButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl gpui::IntoElement {
        use crate::ActiveTheme as _;
        use gpui::{
            InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, prelude::FluentBuilder as _,
        };
        let theme = cx.theme();
        let (background, hovered) = if self.selected {
            (
                Some(theme.color_or("SearchOption.selectedBackground", 0x2E4D89)),
                theme.color_or("SearchOption.selectedHoveredBackground", 0x2F5EB9),
            )
        } else {
            (None, theme.color_or("ActionButton.hoverBackground", 0x3D3F44))
        };
        gpui::div()
            .id(self.id)
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            // `DarculaUIUtil.BUTTON_ARC`.
            .rounded(px(theme.int("Button.arc", 8) as f32 / 2.))
            .when_some(background, |button, background| button.bg(background))
            .hover(|style| style.bg(hovered))
            .cursor(gpui::CursorStyle::PointingHand)
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.prevent_default())
            .when_some(self.on_click, |button, on_click| button.on_click(move |_, window, cx| on_click(window, cx)))
            .child(crate::icon(self.icon))
    }
}

/// The holder's element: its icon at its place, swapped for the hovered icon under the mouse, and
/// its action on a click.
pub fn render_holder(id: impl Into<gpui::ElementId>, extension: &Extension, holder: Holder) -> Option<gpui::AnyElement> {
    use gpui::{
        InteractiveElement as _, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div,
        prelude::FluentBuilder as _,
    };
    if let Some((text, _)) = &extension.text_icon {
        return Some(div().absolute().left(px(holder.icon_x)).top(px(holder.icon_y)).child(text.clone()).into_any_element());
    }
    if let Some(view) = &extension.view {
        let icon = div().absolute().left(px(holder.icon_x)).top(px(holder.icon_y)).size(px(ICON_SIZE)).child(view.clone());
        return Some(icon.into_any_element());
    }
    let icon = extension.icon.clone()?;
    if let Some(toggle) = &extension.toggle {
        let id: gpui::ElementId = id.into();
        let tip = gpui::ElementId::from(SharedString::from(format!("{id}-tip")));
        let on_click = extension.on_click.clone();
        let button = ToggleButton { id, icon, selected: toggle.selected, on_click };
        let holder = div().id(tip.clone()).absolute().left(px(holder.x)).top(px(holder.y)).size(px(TOGGLE_SIZE)).child(button);
        return Some(toggle.tooltip.clone().wrap(holder, tip).into_any_element());
    }
    let hovered = extension.hovered_icon.clone().unwrap_or_else(|| icon.clone());
    let id: gpui::ElementId = id.into();
    let group = SharedString::from(format!("field-extension-{id}"));
    let tip = gpui::ElementId::from(SharedString::from(format!("{id}-tip")));
    let on_click = extension.on_click.clone();
    if extension.focusable {
        return Some(IconButton { id, icon, hovered, holder, tooltip: extension.tooltip.clone(), on_click }.into_any_element());
    }
    let clickable = on_click.is_some();
    // `paintHoverEffect`: the New UI's background under a clickable icon, but the clear one's.
    let highlight = clickable && hovered.as_ref() != CLOSE_HOVERED;
    let (icon_x, icon_y) = (holder.icon_x - holder.x, holder.icon_y - holder.y);
    let place = move || div().absolute().left(px(icon_x)).top(px(icon_y)).size(px(ICON_SIZE));
    let element = div()
        .id(id)
        .group(group.clone())
        .absolute()
        .left(px(holder.x))
        .top(px(holder.y))
        .w(px(holder.size))
        .h(px(holder.height))
        .when(highlight, |d| d.child(HoverBackground { group: group.clone() }))
        .child(place().group_hover(group.clone(), |s| s.invisible()).child(crate::icon(icon)))
        .child(place().invisible().group_hover(group, |s| s.visible()).child(crate::icon(hovered)))
        // `TextFieldWithPopupHandlerUI.updateHoverAndCursor`: the hand over an icon with an action.
        .when(clickable, |d| d.cursor(gpui::CursorStyle::PointingHand))
        .when_some(on_click, |d, on_click| {
            d.on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |_, window, cx| on_click(window, cx))
        });
    Some(match extension.tooltip.clone() {
        Some(tooltip) => tooltip.of_component().wrap(element, tip).into_any_element(),
        None => element.into_any_element(),
    })
}

/// `TextFieldWithPopupHandlerUI.IconButton`: a focusable extension is a button of its own, which Tab reaches and Space presses.
#[derive(gpui::IntoElement)]
struct IconButton {
    id: gpui::ElementId,
    icon: SharedString,
    hovered: SharedString,
    holder: Holder,
    tooltip: Option<crate::help_tooltip::HelpTooltip>,
    /// None while the field is disabled, and the button with it.
    on_click: Option<ClickHandler>,
}

impl gpui::RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl gpui::IntoElement {
        use crate::ActiveTheme as _;
        use gpui::{
            InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
        };
        let enabled = self.on_click.is_some();
        let focus = crate::button::take_focus(&self.id, None, enabled, window, cx);
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active();
        let theme = cx.theme();
        let (ring, arc) = (theme.color_or("Component.focusColor", 0x3871E1), theme.int("Button.arc", 8) as f32);
        let group = SharedString::from(format!("field-extension-{}", self.id));
        let tip = gpui::ElementId::from(SharedString::from(format!("{}-tip", self.id)));
        let Holder { x, y, size, height, icon_x, icon_y } = self.holder;
        let place = move || div().absolute().left(px(icon_x - x)).top(px(icon_y - y)).size(px(ICON_SIZE));
        let on_click = self.on_click;
        let button = div()
            .id(self.id)
            .group(group.clone())
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(size))
            .h(px(height))
            .when(enabled, |button| button.cursor(gpui::CursorStyle::PointingHand))
            // The field around it doesn't take the focus from it. The handlers added last run first, so this one runs after
            // the button took the focus.
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(enabled, |button| button.child(HoverBackground { group: group.clone() }))
            .when(focused, |button| {
                // `DarculaNewUIUtil.drawRoundedRectangle`, `DarculaUIUtil.LW` thick.
                button.child(div().absolute().size_full().rounded(px(arc / 2.)).border_1().border_color(ring))
            })
            .child(place().group_hover(group.clone(), |style| style.invisible()).child(crate::icon(self.icon).disabled(!enabled)))
            .child(place().invisible().group_hover(group, |style| style.visible()).child(crate::icon(self.hovered).disabled(!enabled)));
        let button = match focus {
            Some(focus) => crate::button::with_focus(button, focus, None),
            None => button,
        };
        let button = button.when_some(on_click, |button, on_click| button.on_click(move |_, window, cx| on_click(window, cx)));
        match self.tooltip {
            Some(tooltip) => tooltip.of_component().install_on(button, tip, window, cx),
            None => button,
        }
    }
}

/// The background a hovered icon's holder gets (`ActionButton.hoverBackground`,
/// `DarculaUIUtil.BUTTON_ARC`).
#[derive(gpui::IntoElement)]
struct HoverBackground {
    group: SharedString,
}

impl gpui::RenderOnce for HoverBackground {
    fn render(self, _: &mut Window, cx: &mut App) -> impl gpui::IntoElement {
        use crate::ActiveTheme as _;
        use gpui::{InteractiveElement as _, Styled as _};
        let theme = cx.theme();
        gpui::div()
            .absolute()
            .size_full()
            .rounded(px(theme.int("Button.arc", 8) as f32 / 2.))
            .invisible()
            .bg(theme.color_or("ActionButton.hoverBackground", 0x3D3F44))
            .group_hover(self.group, |style| style.visible())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn margins(top: f32, left: f32, bottom: f32, right: f32) -> Edges<Pixels> {
        Edges { top: px(top), left: px(left), bottom: px(bottom), right: px(right) }
    }

    #[test]
    fn lays_out_a_search_field_with_extension() {
        // `SearchFieldWithExtension`'s field: no insets, `DarculaTextFieldUI`'s margins (2, 6).
        let layout = layout(164., 28., 0., margins(2., 6., 2., 6.), &[Extension::search(true)]);
        assert_eq!((layout.text_left, layout.text_right), (30., 6.));
        assert_eq!((layout.holders[0].icon_x, layout.holders[0].icon_y), (7., 6.));
    }

    #[test]
    fn lays_out_the_settings_search() {
        // `SettingsSearch`: `DarculaTextBorder` insets (3) and the New UI's margins (2, 9, 2, 6);
        // the reference build gives its text field margins of 33 and 8 with no text.
        let empty = layout(233., 34., 3., margins(2., 9., 2., 6.), &[Extension::search(true), Extension::clear(false, |_, _| {})]);
        assert_eq!((empty.text_left - 3., empty.text_right - 3.), (33., 8.));
        assert_eq!((empty.holders[0].icon_x, empty.holders[0].icon_y), (13., 9.));
        let typed = layout(233., 34., 3., margins(2., 9., 2., 6.), &[Extension::search(true), Extension::clear(true, |_, _| {})]);
        assert_eq!(typed.text_right - 3., 26.);
        assert_eq!(typed.holders[1].icon_x, 233. - 3. - 6. - 18. + 1.);
    }
}
