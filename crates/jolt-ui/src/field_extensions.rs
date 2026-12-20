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

type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// An icon's size.
const ICON_SIZE: f32 = 16.;
/// `IconHolder.setIcon`: the New UI's inset of 1 around the icon...
const ICON_INSET: f32 = 1.;
/// ...and a focusable extension's room for its focus border (`DarculaUIUtil.LW` on each side).
const FOCUS_BORDER: f32 = 1.;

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
    /// Shown but not working yet (`crate::unported`): its icon carries the unported mark.
    pub unported: bool,
}

impl Extension {
    /// `SearchExtension`: the magnifier before the text, with the history arrow when the field
    /// keeps a history (`AllIcons.Actions.SearchWithHistory`); `getSearchIconGap` (2) and
    /// `SearchTextField`'s `JTextField.Search.Gap` (4) after it.
    pub fn search(history: bool) -> Self {
        let icon: SharedString = if history { "expui/inline/searchHistory.svg".into() } else { "expui/general/search.svg".into() };
        let mut search = Self::search_icon(icon);
        // The history popup (`SearchTextField.showPopup`) isn't ported.
        search.unported = history;
        search
    }

    fn search_icon(icon: SharedString) -> Self {
        Self {
            icon: Some(icon.clone()),
            hovered_icon: Some(icon),
            before_text: true,
            focusable: false,
            gap: 2.,
            after_icon_offset: 4.,
            on_click: None,
            text_icon: None,
            unported: false,
        }
    }

    /// `ClearExtension`: `AllIcons.Actions.Close` after the text while the field has text
    /// (`getClearIcon`), `getClearIconGap` (2) before it.
    pub fn clear(has_text: bool, on_click: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            icon: has_text.then(|| "expui/general/closeSmall.svg".into()),
            hovered_icon: has_text.then(|| "expui/general/closeSmallHovered.svg".into()),
            before_text: false,
            focusable: false,
            gap: 2.,
            after_icon_offset: 0.,
            on_click: Some(Rc::new(on_click)),
            text_icon: None,
            unported: false,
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
            unported: false,
        }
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
            unported: false,
        }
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
    let (margin_top, margin_bottom) = (f32::from(margins.top), f32::from(margins.bottom));
    let mut margin_left = f32::from(margins.left);
    let mut margin_right = f32::from(margins.right);
    let mut bounds_x = insets + margin_left;
    let mut bounds_width = width - 2. * insets - margin_left - margin_right;
    let bounds_y = insets + margin_top;
    let bounds_height = height - 2. * insets - margin_top - margin_bottom;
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
    let icon = extension.icon.clone()?;
    let hovered = extension.hovered_icon.clone().unwrap_or_else(|| icon.clone());
    let id: gpui::ElementId = id.into();
    let group = SharedString::from(format!("field-extension-{id}"));
    let on_click = extension.on_click.clone();
    Some(
        div()
            .id(id)
            .group(group.clone())
            .absolute()
            .left(px(holder.icon_x))
            .top(px(holder.icon_y))
            .size(px(ICON_SIZE))
            .child(div().absolute().group_hover(group.clone(), |s| s.invisible()).child(crate::icon(icon)))
            .child(div().absolute().invisible().group_hover(group, |s| s.visible()).child(crate::icon(hovered)))
            // `TextFieldWithPopupHandlerUI.handleMouse`: the hand over an icon with an action (the
            // history popup's included, though it isn't ported).
            .when(on_click.is_some() || extension.unported, |d| d.cursor(gpui::CursorStyle::PointingHand))
            .when_some(on_click, |d, on_click| {
                d.on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(move |_, window, cx| on_click(window, cx))
            })
            .when(extension.unported && crate::unported::enabled(), |d| d.child(crate::unported::overlay()))
            .into_any_element(),
    )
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
