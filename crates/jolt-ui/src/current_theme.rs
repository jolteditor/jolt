// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme)
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt

//! Theme keys and their fallbacks for each part of the UI, mirroring `JBUI.CurrentTheme`.
//!
//! Each function reads one value from the active theme and falls back to the default IntelliJ
//! uses in code. Colors given as `0xRRGGBB` fallbacks are the dark variants; they only matter for
//! themes that leave the key out.

use gpui::{Edges, Hsla, Pixels, px};
use jolt_theme::{Insets, Size};

use crate::{Theme, edges};

/// IntelliJ's `arc` values are corner diameters; gpui wants radii.
pub fn radius(arc: i32) -> Pixels {
    px(arc as f32 / 2.0)
}

/// A button's corners (`DarculaUIUtil.BUTTON_ARC`), which `IdeaActionButtonLook` gives the toolbars' buttons too.
pub fn button_radius(t: &Theme) -> Pixels {
    radius(t.int("Button.arc", 6))
}

/// The corners of a field, a combo box or a scroll pane (`DarculaUIUtil.COMPONENT_ARC`).
pub fn component_radius(t: &Theme) -> Pixels {
    radius(t.int("Component.arc", 5))
}

pub mod popup {
    use super::*;

    /// `JBUI.CurrentTheme.Popup.headerForeground(false)`.
    pub fn inactive_header_foreground(t: &Theme) -> Hsla {
        t.color_chain(&["Popup.Header.inactiveForeground", "Label.disabledForeground"], 0x5A5D63)
    }

    /// `JBUI.CurrentTheme.Popup.BACKGROUND`.
    pub fn background(t: &Theme) -> Hsla {
        t.color_chain(&["Popup.background", "List.background"], 0x26282C)
    }

    /// `JBUI.CurrentTheme.Popup.separatorColor`.
    pub fn separator(t: &Theme) -> Hsla {
        t.color_or("Popup.separatorColor", 0x33353B)
    }

    /// `Popup.Selection`'s `LEFT_RIGHT_INSET`, the left one of its `innerInsets` and its `ARC`: a row's selection, as a
    /// `SelectablePanel` has it.
    pub fn selection(t: &Theme) -> (f32, f32, f32) {
        let inset = t.int("Popup.Selection.leftRightInset", 8) as f32;
        let inner = f32::from(t.insets("Popup.Selection.innerInsets", Insets::new(0, 8, 0, 8)).left);
        (inset, inner, t.int("Popup.Selection.arc", 8) as f32)
    }
}

pub mod window {
    use super::*;

    /// The frame behind the islands (`MainWindow.background`).
    pub fn background(t: &Theme) -> Hsla {
        t.color_chain(&["MainWindow.background", "Panel.background"], 0x2B2D30)
    }

    pub fn foreground(t: &Theme) -> Hsla {
        t.color_chain(&["Label.foreground", "*.foreground"], 0xDFE1E5)
    }

    /// Secondary text, such as hints and empty-state text (`Label.infoForeground`).
    pub fn info_foreground(t: &Theme) -> Hsla {
        t.color_chain(&["Label.infoForeground", "Component.infoForeground"], 0x6F737A)
    }

    pub fn disabled_foreground(t: &Theme) -> Hsla {
        t.color_chain(&["Label.disabledForeground", "*.disabledForeground"], 0x5A5D63)
    }

    pub fn separator(t: &Theme) -> Hsla {
        t.color_or("Separator.separatorColor", 0x393B40)
    }
}

pub mod islands {
    use super::*;

    /// Corner radius of an island (`Island.arc`).
    pub fn radius(t: &Theme) -> Pixels {
        super::radius(t.int("Island.arc", 20))
    }

    /// Space each island keeps to its neighbors: half of `Island.borderWidth`, so two islands are
    /// `Island.borderWidth` apart.
    pub fn margin(t: &Theme) -> Pixels {
        px((t.int("Island.borderWidth", 6) as f32 / 2.0).ceil())
    }

    /// `IslandsInactiveFrameGraphics2D`: how opaque the frame's parts around the islands (the main toolbar, the tool window
    /// bars, the status bar) are painted, less in a window that isn't active.
    pub fn frame_opacity(t: &Theme, active: bool) -> f32 {
        if active || !t.is_islands() { 1. } else { t.float("Island.inactiveAlpha", 0.5) }
    }

    /// `Island.ToolWindow.insets`: where tool window content starts inside the island component.
    pub fn tool_window_insets(t: &Theme) -> Edges<Pixels> {
        t.insets("Island.ToolWindow.insets", Insets::all(3))
    }

    /// `Island.Editor.insets`: where the editors start inside the island component. One pixel less
    /// than the frame, so the editors' outer pixels lie under it.
    pub fn editor_insets(t: &Theme) -> Edges<Pixels> {
        t.insets("Island.Editor.insets", Insets::all(2))
    }

    pub fn border_color(t: &Theme) -> Hsla {
        t.color_opt("Island.borderColor").unwrap_or_else(|| super::window::background(t))
    }
}

pub mod main_toolbar {
    use super::*;

    pub fn background(t: &Theme, active: bool) -> Hsla {
        let key = if active { "MainToolbar.background" } else { "MainToolbar.inactiveBackground" };
        t.color_opt(key).unwrap_or_else(|| super::window::background(t))
    }

    pub fn foreground(t: &Theme) -> Hsla {
        t.color_chain(&["MainToolbar.foreground", "Label.foreground"], 0xDFE1E5)
    }

    /// `MainToolbar.Icon.insets` (`mainToolbarButtonInsets`): the empty border of main toolbar
    /// buttons and combo widgets, around the area their hover background fills.
    pub fn icon_insets(t: &Theme) -> Edges<Pixels> {
        t.insets("MainToolbar.Icon.insets", Insets::all(0))
    }

    /// `JBUI.CurrentTheme.MainToolbar.borderColor` (transparent with Islands).
    pub fn border_color(t: &Theme) -> Hsla {
        t.color_chain(&["MainToolbar.borderColor", "Borders.color"], 0x393B40)
    }

    /// `HEADER_HEIGHT_DFM`: the window header's without the toolbar.
    pub const COMPACT_HEADER_HEIGHT: Pixels = px(30.);

    /// The toolbar height: the window header's (`CustomWindowHeaderUtil.getPreferredWindowHeaderHeight`,
    /// which `MacToolbarFrameHeader` uses too): `HEADER_HEIGHT_NORMAL`, or `HEADER_HEIGHT_COMPACT`
    /// in compact mode.
    pub fn height(t: &Theme) -> Pixels {
        const HEADER_HEIGHT_NORMAL: f32 = 40.;
        const HEADER_HEIGHT_COMPACT: f32 = 32.;
        px(if t.is_compact() { HEADER_HEIGHT_COMPACT } else { HEADER_HEIGHT_NORMAL })
    }

    /// `JBUI.CurrentTheme.Toolbar.experimentalToolbarFont`.
    pub fn font_size(t: &Theme) -> Pixels {
        t.font_size_with_offset("MainToolbar.fontSizeOffset")
    }

    /// `experimentalToolbarButtonIconSize`, also the project icon's (`recentProjectAvatarIconSize`).
    pub fn icon_size(t: &Theme) -> i32 {
        t.int("MainToolbar.Button.iconSize", 20)
    }

    /// `MainToolbar.Button.size`.
    pub fn button_size(t: &Theme) -> Pixels {
        t.size("MainToolbar.Button.size", Size::new(30, 30)).height
    }

    pub fn button_radius(t: &Theme) -> Pixels {
        radius(t.int("MainToolbar.Button.arc", 12))
    }

    /// `getHeaderBackgroundColor` for a button under the pointer; `gradient` is whether the project's gradient shows
    /// (`ProjectWindowCustomizerService.isActive`).
    pub fn icon_hover_background(t: &Theme, gradient: bool) -> Hsla {
        if gradient {
            return t.color_chain(&["MainToolbar.Dropdown.transparentHoverBackground", "MainToolbar.Icon.hoverBackground"], 0x4C5052);
        }
        let color = t.exact_color("MainToolbar.Icon.hoverBackground").or_else(|| t.exact_color("ActionButton.hoverBackground"));
        color.unwrap_or(gpui::transparent_black())
    }

    /// The same for a pressed one.
    pub fn icon_pressed_background(t: &Theme, gradient: bool) -> Hsla {
        if gradient {
            return icon_hover_background(t, gradient);
        }
        let color = t.exact_color("MainToolbar.Icon.pressedBackground").or_else(|| t.exact_color("ActionButton.pressedBackground"));
        color.unwrap_or(gpui::transparent_black())
    }

    pub mod dropdown {
        use super::*;

        /// Padding inside a dropdown widget such as the project or branch selector.
        pub fn border_insets(t: &Theme) -> Edges<Pixels> {
            t.insets("MainToolbar.Dropdown.borderInsets", Insets::new(5, 10, 5, 6))
        }

        pub fn radius(t: &Theme) -> Pixels {
            super::radius(t.int("MainToolbar.Dropdown.arc", 12))
        }

        /// The window title's color in the narrow header (`SimpleCustomDecorationPath.updateLabelForeground`).
        pub fn title_foreground(t: &Theme) -> Hsla {
            t.color_chain(&["MainToolbar.Dropdown.foreground", "Label.foreground"], 0xDFE1E5)
        }

        /// `ToolbarComboButtonUI.paintBackground`'s color for a combo under the pointer or with its popup.
        pub fn hover_background(t: &Theme, gradient: bool) -> Hsla {
            const KEYS: [&str; 3] =
                ["MainToolbar.Dropdown.transparentHoverBackground", "MainToolbar.Dropdown.hoverBackground", "Panel.background"];
            t.color_chain(if gradient { &KEYS } else { &KEYS[1..] }, 0x393B40)
        }

        /// The same for the selected file's (`FilenameToolbarWidget`).
        pub fn file_hover_background(t: &Theme, gradient: bool) -> Hsla {
            if gradient {
                return hover_background(t, gradient);
            }
            t.color_opt("MainToolbar.Dropdown.background").unwrap_or_else(|| foreground(t))
        }
    }

    /// `JBUI.CurrentTheme.MainToolbar.SplitDropdown`.
    pub mod split_dropdown {
        use super::*;

        pub fn separator_margin(t: &Theme) -> Edges<Pixels> {
            t.insets("MainToolbar.SplitDropdown.separatorMargin", Insets::new(5, 3, 5, 3))
        }

        pub fn left_part_margin(t: &Theme) -> Edges<Pixels> {
            t.insets("MainToolbar.SplitDropdown.leftPartMargin", Insets::new(3, 7, 3, 7))
        }

        pub fn right_part_margin(t: &Theme) -> Edges<Pixels> {
            t.insets("MainToolbar.SplitDropdown.rightPartMargin", Insets::all(3))
        }

        pub fn separator_color(t: &Theme) -> Option<Hsla> {
            t.color_opt("MainToolbar.separatorColor")
        }
    }
}

/// The items of a menu bar (`IdeaMenuUI`, `DarculaMenuItemBorder`, `JBUI.CurrentTheme.MainMenu`).
pub mod main_menu {
    use super::*;

    pub fn foreground(t: &Theme) -> Hsla {
        t.color_chain(&["MainMenu.foreground", "Menu.foreground"], 0xD1D3D9)
    }

    pub fn selection_foreground(t: &Theme) -> Hsla {
        t.color_chain(&["MainMenu.selectionForeground", "Menu.selectionForeground"], 0xD1D3D9)
    }

    /// `UIUtil.getMenuItemDisabledForeground`.
    pub fn disabled_foreground(t: &Theme) -> Hsla {
        t.color_or("MenuItem.disabledForeground", 0x4C4F56)
    }

    /// `IdeMenuHelper.updateUI`: another one where the project's gradient is behind the menu.
    pub fn selection_background(t: &Theme, gradient: bool) -> Hsla {
        let key = if gradient { "MainMenu.transparentSelectionBackground" } else { "MainMenu.selectionBackground" };
        t.color_chain(&[key, "Menu.selectionBackground"], 0x2A4371)
    }

    /// How far the selection stays from an item's edges.
    pub fn selection_insets(t: &Theme, full_screen: bool) -> Edges<Pixels> {
        if full_screen {
            return t.insets("MainMenu.Selection.fullScreenOuterInsets", Insets::new(2, 0, 2, 0));
        }
        t.insets("MainMenu.Selection.outerInsets", Insets::new(5, 0, 5, 0))
    }

    pub fn selection_radius(t: &Theme, full_screen: bool) -> Pixels {
        if full_screen { radius(t.int("MainToolbar.Selection.fullScreenArc", 8)) } else { main_toolbar::dropdown::radius(t) }
    }
}

pub mod run_widget {
    use super::*;

    /// The stroke color of the Run and Debug buttons (`RunWidget.runIconColor`).
    pub fn run_icon_color(t: &Theme) -> Hsla {
        t.color_or("RunWidget.runIconColor", 0x5FAD65)
    }

    /// The stroke color of the other run widget buttons (`RunWidget.iconColor`).
    pub fn icon_color(t: &Theme) -> Hsla {
        t.color_or("RunWidget.iconColor", 0xFFFFFF)
    }

    /// `JBUI.CurrentTheme.RunWidget.configurationSelectorFont`.
    pub fn selector_font_size(t: &Theme) -> Pixels {
        t.font_size_with_offset("RunWidget.configurationSelectorFontSizeOffset")
    }

    /// The least size of a run widget button: `RunWidget.actionButtonWidth` by
    /// `RunWidget.toolbarHeight`.
    pub fn button_size(t: &Theme) -> gpui::Size<Pixels> {
        gpui::size(px(t.int("RunWidget.actionButtonWidth", 30) as f32), px(t.int("RunWidget.toolbarHeight", 30) as f32))
    }

    /// The empty border of run widget buttons: `MainToolbar.Icon.insets` vertically,
    /// `RunWidget.toolbarBorderDirectionalGap` on the sides (`RedesignedRunWidget`).
    pub fn button_insets(t: &Theme) -> Edges<Pixels> {
        let icon = super::main_toolbar::icon_insets(t);
        let gap = px(t.int("RunWidget.toolbarBorderDirectionalGap", 2) as f32);
        Edges { top: icon.top, right: gap, bottom: icon.bottom, left: gap }
    }

    /// The run widget toolbar's border when it is the first component of its group: nothing on the
    /// left, 16 on the right (`RedesignedRunWidget`).
    pub const TOOLBAR_RIGHT_INSET: Pixels = px(16.);

    /// The margins of the run configuration selector (`RedesignedRunConfigurationSelector`).
    pub fn selector_margins(_t: &Theme) -> Edges<Pixels> {
        edges(Insets::new(0, 10, 0, 6))
    }
}

pub mod action_button {
    use super::*;

    pub fn hover_background(t: &Theme) -> Hsla {
        t.color_or("ActionButton.hoverBackground", 0x393B40)
    }

    pub fn pressed_background(t: &Theme) -> Hsla {
        t.color_or("ActionButton.pressedBackground", 0x43454A)
    }

    pub fn focused_border(t: &Theme) -> Hsla {
        t.color_or("ActionButton.focusedBorderColor", 0x5EACD0)
    }

    /// The line in a split button that is hovered or pressed.
    pub fn hover_separator(t: &Theme) -> Hsla {
        t.color_or("ActionButton.hoverSeparatorColor", if t.is_dark() { 0x6B6B6B } else { 0xB3B3B3 })
    }

    /// The square size of a toolbar action button (`ActionToolbar.experimentalToolbarMinimumButtonSize`).
    pub fn size(t: &Theme) -> Pixels {
        t.size("ActionToolbar.experimentalToolbarMinimumButtonSize", Size::new(26, 26)).height
    }

    pub fn radius(t: &Theme) -> Pixels {
        super::radius(t.int("ActionButton.arc", 8))
    }

    /// `JBUI.CurrentTheme.Toolbar.SEPARATOR_COLOR`.
    pub fn separator(t: &Theme) -> Hsla {
        t.color_chain(&["ToolBar.separatorColor", "Separator.separatorColor"], 0x43454A)
    }
}

pub mod tool_window {
    use super::*;

    pub fn background(t: &Theme) -> Hsla {
        t.color_chain(&["ToolWindow.background", "*.background"], 0x2B2D30)
    }

    /// `JBUI.CurrentTheme.ToolWindow.headerHeight` (`defaultHeaderHeight` is 41).
    pub fn header_height(t: &Theme) -> Pixels {
        t.px("ToolWindow.Header.height", 41)
    }

    /// `BaseLabel.getLabelFont` and `TabsUtil.getLabelFont`: the header's font, which a custom font replaces.
    pub fn header_font_size(t: &Theme) -> Pixels {
        if t.has_custom_font() { t.ui_font_size } else { t.font_size_with_offset("ToolWindow.Header.fontSizeOffset") }
    }

    pub fn header_foreground(t: &Theme) -> Hsla {
        t.color_chain(&["ToolWindow.Header.foreground", "Label.foreground"], 0xDFE1E5)
    }

    /// `ToolWindow.Header.labelLeftRightInsets`: space left of the title and right of it.
    pub fn header_label_insets(t: &Theme) -> Edges<Pixels> {
        t.insets("ToolWindow.Header.labelLeftRightInsets", Insets::new(0, 12, 0, 16))
    }

    /// `headerTabLeftRightInsets`: the insets of a content tab in the header (`ContentLabel`).
    pub fn tab_insets(t: &Theme) -> Edges<Pixels> {
        t.insets("ToolWindow.HeaderTab.leftRightInsets", Insets::new(0, 12, 0, 12))
    }

    /// A content tab's text (`BaseLabel`: `JBColor.foreground()`).
    pub fn header_tab_foreground(t: &Theme) -> Hsla {
        t.color_or("Label.foreground", 0xDFE1E5)
    }

    /// The selected content tab's text among several (`underlinedTabForeground`, or
    /// `underlinedTabInactiveForeground` while the tool window is inactive).
    pub fn underlined_tab_foreground(t: &Theme, active: bool) -> Hsla {
        let active_color = t.color_chain(
            &["ToolWindow.HeaderTab.underlinedTabForeground", "DefaultTabs.underlinedTabForeground", "Label.foreground"],
            0xDFE1E5,
        );
        if active { active_color } else { t.color_opt("ToolWindow.HeaderTab.underlinedTabInactiveForeground").unwrap_or(active_color) }
    }

    pub fn header_toolbar_insets(t: &Theme) -> Edges<Pixels> {
        t.insets("ToolWindow.Header.toolbarLeftRightInsets", Insets::new(0, 12, 0, 8))
    }

    pub mod stripe {
        use super::*;

        pub fn background(t: &Theme) -> Hsla {
            t.color_opt("ToolWindow.Stripe.background").unwrap_or_else(|| super::super::window::background(t))
        }

        pub fn separator(t: &Theme) -> Hsla {
            t.color_or("ToolWindow.Stripe.separatorColor", 0x393B40)
        }

        /// `StripeToolbar.Button.size`: the cell each stripe button takes (37x40 in Islands).
        pub fn button_size(t: &Theme) -> gpui::Size<Pixels> {
            t.size("StripeToolbar.Button.size", Size::new(40, 40))
        }

        pub fn icon_size(t: &Theme) -> Pixels {
            t.px("StripeToolbar.Button.iconSize", 20)
        }

        /// Space between the cell edge and the button's background, for the left or right stripe.
        pub fn icon_padding(t: &Theme, left: bool, names: bool) -> Edges<Pixels> {
            let side = if left { "left" } else { "right" };
            let with_name = if names { "WithName" } else { "" };
            t.insets(&format!("StripeToolbar.Button.{side}StripeIcon{with_name}.padding"), Insets::all(5))
        }

        /// `stripeToolbarTextOffset`: how far a button's name is off the middle.
        pub fn text_offset(t: &Theme, left: bool) -> f32 {
            let side = if left { "left" } else { "right" };
            t.int(&format!("StripeToolbar.Button.{side}StripeTextOffset"), 0) as f32
        }

        pub fn button_radius(t: &Theme) -> Pixels {
            super::super::radius(t.int("Button.ToolWindow.arc", if t.is_compact() { 8 } else { 12 }))
        }

        pub fn button_hover_background(t: &Theme) -> Hsla {
            t.color_chain(&["ToolWindow.Button.hoverBackground", "ActionButton.hoverBackground"], 0x393B40)
        }

        pub fn button_selected_background(t: &Theme) -> Hsla {
            t.color_or("ToolWindow.Button.selectedBackground", 0x3573F0)
        }

        pub fn button_selected_foreground(t: &Theme) -> Hsla {
            t.color_or("ToolWindow.Button.selectedForeground", 0xFFFFFF)
        }

        /// A visible tool window without focus shows its button pushed (`SquareStripeButtonLook`).
        pub fn button_pushed_background(t: &Theme) -> Hsla {
            super::super::action_button::pressed_background(t)
        }

        pub fn button_pushed_border(t: &Theme) -> Hsla {
            t.color_or("ActionButton.pressedBorderColor", 0x5C6164)
        }
    }
}

pub mod editor_tabs {
    //! `JBUI.CurrentTheme.EditorTabs`, the editor tab layout of `JBEditorTabs` and `TabLabel`, and
    //! the colors of `IslandsTabPainter`.

    use super::*;

    pub fn background(t: &Theme) -> Hsla {
        t.color_chain(&["EditorTabs.background", "ToolWindow.background"], 0x1E1F22)
    }

    /// `editorTabRowHeight()`: the tool window header height, which the tab labels fill.
    pub fn row_height(t: &Theme) -> Pixels {
        super::tool_window::header_height(t)
    }

    /// `JBUI.CurrentTheme.EditorTabs.font`.
    pub fn font_size(t: &Theme) -> Pixels {
        t.font_size_with_offset("EditorTabs.fontSizeOffset")
    }

    /// `TabTheme.topBorderThickness`: the tabs border above the labels, also the
    /// `layoutInsets.top` the labels and the editor below them start after.
    pub const TOP_BORDER: Pixels = px(1.);

    /// `IslandsTabPainter.firstTabOffset`: before the first tab.
    pub const FIRST_TAB_OFFSET: Pixels = px(3.);

    /// `IslandsTabTheme.borderColor`: the line under the tab row.
    pub fn under_tabs_border_color(t: &Theme) -> Hsla {
        t.color_chain(&["EditorTabs.underTabsBorderColor", "EditorTabs.borderColor", "DefaultTabs.borderColor", "Borders.color"], 0x393B40)
    }

    /// `JBTabsImpl.getActionsInsets` for horizontal tabs in the New UI: around the tab row actions.
    pub fn actions_insets(_t: &Theme) -> Edges<Pixels> {
        edges(Insets::new(0, 5, 0, 8))
    }

    /// `JBTabsImpl.getActionsInsets` for tabs at a side in the New UI.
    pub fn side_actions_insets(_t: &Theme) -> Edges<Pixels> {
        edges(Insets::new(4, 8, 4, 3))
    }

    /// `EditorTabs.tabInsets`: the tab label's insets (negative vertically in the New UI).
    pub fn tab_insets(t: &Theme) -> Edges<Pixels> {
        t.insets("EditorTabs.tabInsets", Insets::new(-7, 8, -7, 8))
    }

    /// `EditorTabs.tabContentActionsRightInsets`: around the label content when the close button
    /// is on the right.
    pub fn content_insets(t: &Theme) -> Edges<Pixels> {
        t.insets("EditorTabs.tabContentActionsRightInsets", Insets::new(0, 4, 0, 6))
    }

    /// `EditorTabs.tabContentActionsLeftInsets`: the same with the button on the left.
    pub fn left_content_insets(t: &Theme) -> Edges<Pixels> {
        t.insets("EditorTabs.tabContentActionsLeftInsets", Insets::new(0, 6, 0, 0))
    }

    /// `EditorTabbedContainer`'s `iconTextGap`.
    pub const ICON_TEXT_GAP: Pixels = px(4.);

    /// JBUI.CurrentTheme.EditorTabs.tabContentInsets(null) for a label without an action panel.
    pub fn no_action_insets(t: &Theme) -> Edges<Pixels> {
        t.insets("EditorTabs.tabContentActionsNoneInsets", Insets::new(0, 4, 0, 0))
    }

    pub fn vertical_tab_insets(t: &Theme) -> Edges<Pixels> {
        t.insets("EditorTabs.verticalTabInsets", Insets::new(-2, 8, -2, 8))
    }

    /// The text of tabs other than the selected one.
    pub fn foreground(t: &Theme) -> Hsla {
        t.color_chain(&["Label.foreground", "*.foreground"], 0xDFE1E5)
    }

    /// The selected tab's text: `underlinedTabForeground` while the tabs have focus, else
    /// `underlinedTabInactiveForeground` (`TabLabel.getActiveTextColor`, `IslandsTabTheme`).
    pub fn selected_foreground(t: &Theme, active: bool) -> Hsla {
        if active {
            t.color_opt("EditorTabs.underlinedTabForeground")
                .or_else(|| t.color_opt("DefaultTabs.underlinedTabForeground"))
                .unwrap_or_else(|| foreground(t))
        } else {
            t.color_opt("EditorTabs.underlinedTabInactiveForeground")
                .unwrap_or_else(|| hsla_rgb(if t.is_dark() { 0xFFFFFF } else { 0x000000 }))
        }
    }

    /// `EditorTabs.unselectedAlpha`: the icon opacity of tabs that are neither selected nor hovered.
    pub fn unselected_alpha(t: &Theme) -> f32 {
        t.float("EditorTabs.unselectedAlpha", 1.)
    }

    /// `EditorTabs.unselectedBlend`: how far the text of such tabs goes from the background to its
    /// color (`EditorTabLabel.editLabelForeground`).
    pub fn unselected_blend(t: &Theme) -> f32 {
        t.float("EditorTabs.unselectedBlend", 1.)
    }

    /// `IslandsTabPainter.getColors`: the fill and border of a tab, either possibly absent.
    pub fn pill_colors(t: &Theme, active: bool, hovered: bool, selected: bool) -> (Option<Hsla>, Option<Hsla>) {
        let dark = t.is_dark();
        let hover =
            || Some(t.color_opt("EditorTabs.hoverBackground").unwrap_or_else(|| hsla_argb(if dark { 0x80343E51 } else { 0x80E5EEFF })));
        let inactive_border = || Some(t.color_opt("EditorTabs.inactiveUnderlinedTabBorderColor").unwrap_or_else(|| hsla_argb(0x807F99C3)));
        match (selected, active, hovered) {
            (true, true, _) => (
                Some(t.color_or("EditorTabs.underlinedTabBackground", if dark { 0x343E51 } else { 0xE5EEFF })),
                Some(t.color_or("EditorTabs.underlinedBorderColor", 0x7F99C3)),
            ),
            (true, false, true) => (hover(), inactive_border()),
            (true, false, false) => (t.color_opt("EditorTabs.inactiveUnderlinedTabBackground"), inactive_border()),
            (false, _, true) => (hover(), t.color_opt("EditorTabs.hoverBorderColor")),
            (false, _, false) => (t.color_opt("EditorTabs.regularBackground"), t.color_opt("EditorTabs.regularBorderColor")),
        }
    }

    /// `IslandsTabPainter.paintTab`: the tab's rounded rectangle is this tall at most...
    pub fn pill_height(t: &Theme) -> Pixels {
        px(if t.is_compact() { 24. } else { 28. })
    }

    /// ...leaves at least this much of the label above and below it, less for tabs at a side
    /// (`JBTabsPosition.isSide`)...
    pub fn pill_min_v_offset(t: &Theme, side: bool) -> Pixels {
        px(if t.is_compact() {
            4.
        } else if side {
            6.
        } else {
            8.
        })
    }

    /// ...and is this far in from the label's sides (`getHOffsetUnscaled`).
    pub fn pill_h_offset(t: &Theme, side: bool) -> Pixels {
        px(if side {
            6.
        } else if t.is_compact() {
            2.
        } else {
            4.
        })
    }

    /// `JBTabsImpl.DEFAULT_MAX_TAB_WIDTH` and `MIN_TAB_WIDTH`: how wide tabs at a side get, unless their divider was dragged, and
    /// the least it can be dragged to.
    pub const SIDE_TABS_LIMIT: Pixels = px(300.);
    pub const SIDE_TABS_MINIMUM: f32 = 75.;

    /// `ide.editor.tabs.fadeout.width`: the end of a cut off tab that fades out.
    pub const FADEOUT_WIDTH: Pixels = px(10.);

    /// `IslandsUICustomization.getSingleRowTabInsets`: tabs at a side in compact mode start this
    /// far down.
    pub fn side_tabs_top_inset(t: &Theme) -> Pixels {
        px(if t.is_compact() { 3. } else { 0. })
    }

    /// Its arc is the main toolbar button's.
    pub fn pill_radius(t: &Theme) -> Pixels {
        super::main_toolbar::button_radius(t)
    }

    fn hsla_rgb(rgb: u32) -> Hsla {
        crate::hsla(jolt_theme::Color::from_rgb(rgb))
    }

    fn hsla_argb(argb: u32) -> Hsla {
        crate::hsla(jolt_theme::Color::rgba((argb >> 16) as u8, (argb >> 8) as u8, argb as u8, (argb >> 24) as u8))
    }
}

pub mod status_bar {
    use super::*;

    pub fn background(t: &Theme) -> Hsla {
        t.color_opt("StatusBar.background").unwrap_or_else(|| super::window::background(t))
    }

    /// `StatusBar.borderColor`, painted `StatusBar.topBorderWidth` thick along the top.
    pub fn border_color(t: &Theme) -> Hsla {
        t.color_or("StatusBar.borderColor", 0x919191)
    }

    pub fn widget_foreground(t: &Theme) -> Hsla {
        t.color_chain(&["StatusBar.Widget.foreground", "Label.foreground"], 0xCED0D6)
    }

    pub fn widget_hover_foreground(t: &Theme) -> Hsla {
        t.color_chain(&["StatusBar.Widget.hoverForeground", "Label.foreground"], 0xDFE1E5)
    }

    pub fn widget_pressed_foreground(t: &Theme) -> Hsla {
        t.color_chain(&["StatusBar.Widget.pressedForeground", "Label.foreground"], 0xDFE1E5)
    }

    pub fn widget_hover_background(t: &Theme) -> Hsla {
        t.color_or("StatusBar.Widget.hoverBackground", 0x393B40)
    }

    /// An item of the navigation bar (`JBUI.CurrentTheme.StatusBar.Breadcrumbs`).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Breadcrumb {
        pub hovered: bool,
        pub selected: bool,
        pub focused: bool,
        /// In the bar that shows over the editor.
        pub floating: bool,
    }

    /// `NavBarItemComponent.update`: an item's text color.
    pub fn breadcrumb_foreground(t: &Theme, item: Breadcrumb) -> Hsla {
        let keys: &[&str] = match item {
            Breadcrumb { hovered: true, .. } => &["StatusBar.Breadcrumbs.hoverForeground", "Label.foreground"],
            Breadcrumb { selected: true, focused: true, .. } => &["StatusBar.Breadcrumbs.selectionForeground", "List.selectionForeground"],
            Breadcrumb { selected: true, .. } => {
                &["StatusBar.Breadcrumbs.selectionInactiveForeground", "List.selectionInactiveForeground", "List.foreground"]
            }
            Breadcrumb { floating: true, .. } => &["StatusBar.Breadcrumbs.floatingForeground", "Label.foreground"],
            _ => &["StatusBar.Breadcrumbs.foreground", "StatusBar.Widget.foreground", "Label.foreground"],
        };
        t.color_chain(keys, 0xCED0D6)
    }

    /// `NavBarItemComponent.highlightColor`: what is behind an item.
    pub fn breadcrumb_highlight(t: &Theme, item: Breadcrumb) -> Option<Hsla> {
        let (keys, fallback): (&[&str], u32) = match item {
            Breadcrumb { hovered: true, .. } => (&["StatusBar.Breadcrumbs.hoverBackground", "ActionButton.hoverBackground"], 0x393B40),
            Breadcrumb { selected: true, focused: true, .. } => {
                (&["StatusBar.Breadcrumbs.selectionBackground", "List.selectionBackground"], 0x2E436E)
            }
            Breadcrumb { selected: true, .. } => {
                (&["StatusBar.Breadcrumbs.selectionInactiveBackground", "List.selectionInactiveBackground"], 0x43454A)
            }
            _ => return None,
        };
        Some(t.color_chain(keys, fallback))
    }
}

/// `JBUI.CurrentTheme.List`.
pub mod list {
    use super::*;

    /// `List.rowHeight`.
    pub fn row_height(t: &Theme) -> Pixels {
        t.px("List.rowHeight", 24)
    }

    /// `UIUtil.getListBackground`.
    pub fn background(t: &Theme) -> Hsla {
        t.color_or("List.background", 0x2B2D30)
    }

    /// `List.border`: a list's insets, which `BasicListUI` installs.
    pub fn insets(t: &Theme) -> Edges<Pixels> {
        let border = match t.defaults().get("List.border") {
            Some(jolt_theme::Value::Border(jolt_theme::Border::Empty(insets))) => Some(*insets),
            Some(jolt_theme::Value::Insets(insets)) => Some(*insets),
            _ => None,
        };
        edges(border.unwrap_or(Insets::all(0)))
    }
}

pub mod tree {
    use super::*;

    pub fn background(t: &Theme) -> Hsla {
        t.color_or("Tree.background", 0x191A1C)
    }

    pub fn row_height(t: &Theme) -> Pixels {
        t.px("Tree.rowHeight", 24)
    }

    /// `Tree.border`: the tree's insets.
    pub fn insets(t: &Theme) -> Edges<Pixels> {
        let border = match t.defaults().get("Tree.border") {
            Some(jolt_theme::Value::Border(jolt_theme::Border::Empty(insets))) => Some(*insets),
            Some(jolt_theme::Value::Insets(insets)) => Some(*insets),
            _ => None,
        };
        edges(border.unwrap_or(Insets::all(0)))
    }

    /// `Tree.leftChildIndent`.
    pub fn left_child_indent(t: &Theme) -> i32 {
        t.int("Tree.leftChildIndent", 7)
    }

    /// `Tree.rightChildIndent`.
    pub fn right_child_indent(t: &Theme) -> i32 {
        t.int("Tree.rightChildIndent", 11)
    }

    /// `JBUI.CurrentTheme.Tree.ARC` (`Tree.Selection.arc`): the selection's corner arc.
    pub fn selection_radius(t: &Theme) -> Pixels {
        super::radius(t.int("Tree.Selection.arc", 8))
    }

    pub fn foreground(t: &Theme) -> Hsla {
        t.color_chain(&["Tree.foreground", "Label.foreground"], 0xDFE1E5)
    }

    /// `Tree.Selection.foreground`.
    pub fn selection_foreground(t: &Theme, focused: bool) -> Hsla {
        if focused {
            t.color_chain(&["Tree.selectionForeground", "Label.selectedForeground", "Label.foreground"], 0xDFE1E5)
        } else {
            t.color_chain(&["Tree.selectionInactiveForeground", "Tree.foreground", "Label.foreground"], 0xDFE1E5)
        }
    }

    /// The color a focused tree's selected rows take whatever their own, in the themes that say so
    /// (`JBUI.CurrentTheme.Component.forceFocusedSelectionForeground`,
    /// `UIUtil.getTreeSelectionForeground`).
    pub fn forced_selection_foreground(t: &Theme) -> Option<Hsla> {
        let forced = t.bool("Tree.forceFocusedSelectionForeground", t.bool("Component.forceFocusedSelectionForeground", false));
        forced.then(|| t.color_chain(&["Tree.selectionForeground", "Label.selectedForeground", "Label.foreground"], 0xDFE1E5))
    }

    pub fn selection_background(t: &Theme, focused: bool) -> Hsla {
        if focused { t.color_or("Tree.selectionBackground", 0x2E436E) } else { t.color_or("Tree.selectionInactiveBackground", 0x43454A) }
    }

    pub fn hover_background(t: &Theme) -> Hsla {
        t.color_chain(&["Tree.hoverBackground", "List.hoverBackground"], 0x2E3035)
    }
}

/// `JBUI.CurrentTheme.BigPopup.maxListHeight`.
pub fn big_popup_max_list_height() -> Pixels {
    px(600.)
}

/// `JBUI.CurrentTheme.Table` and the table header's keys (`DarculaTableHeaderUI`).
pub mod table {
    use super::*;

    /// `Table.rowHeight`, the least a row is.
    pub fn row_height(t: &Theme) -> f32 {
        t.int("Table.rowHeight", 20) as f32
    }

    pub fn background(t: &Theme) -> Hsla {
        t.color_or("Table.background", 0x1E1F22)
    }

    pub fn foreground(t: &Theme) -> Hsla {
        t.color_chain(&["Table.foreground", "Label.foreground"], 0xDFE1E5)
    }

    pub fn selection_background(t: &Theme, focused: bool) -> Hsla {
        if focused { t.color_or("Table.selectionBackground", 0x2E436E) } else { t.color_or("Table.selectionInactiveBackground", 0x43454A) }
    }

    pub fn selection_foreground(t: &Theme, focused: bool) -> Hsla {
        if focused {
            t.color_chain(&["Table.selectionForeground", "Label.selectedForeground", "Label.foreground"], 0xDFE1E5)
        } else {
            t.color_chain(&["Table.selectionInactiveForeground", "Table.foreground", "Label.foreground"], 0xDFE1E5)
        }
    }

    /// `Table.gridColor`.
    pub fn grid(t: &Theme) -> Hsla {
        t.color_or("Table.gridColor", 0x4F5152)
    }

    /// `JBTable.getHoveredRowBackground`: `Table.Hover.background(true)`.
    pub fn hover_background(t: &Theme) -> Hsla {
        t.color_or("Table.hoverBackground", 0x2E3035)
    }

    /// `TableHeader.height`, the least the header is.
    pub fn header_height(t: &Theme) -> f32 {
        t.int("TableHeader.height", 25) as f32
    }

    pub fn header_background(t: &Theme) -> Hsla {
        t.color_chain(&["TableHeader.background", "Table.background"], 0x1E1F22)
    }

    pub fn header_foreground(t: &Theme) -> Hsla {
        t.color_chain(&["TableHeader.foreground", "Label.foreground"], 0xDFE1E5)
    }

    /// `DarculaTableSelectedCellHighlightBorder`'s line, which the themes name for `Table.focusCellHighlightBorder`.
    pub fn focused_cell_border(t: &Theme) -> Hsla {
        gpui::rgb(if t.is_dark() { 0x79C0FF } else { 0x000000 }).into()
    }

    /// `JBTable`'s and its header's `disabledForeground`, `JBColor.gray` where unset.
    pub fn disabled_foreground(t: &Theme) -> Hsla {
        t.color_chain(&["Table.disabledForeground", "*.disabledForeground"], 0x808080)
    }

    pub fn header_disabled_foreground(t: &Theme) -> Hsla {
        t.color_chain(&["TableHeader.disabledForeground", "*.disabledForeground"], 0x808080)
    }

    /// `TableHeader.bottomSeparatorColor` and `separatorColor` (`ColorUtil.shift` of the
    /// background where unset).
    pub fn header_bottom_separator(t: &Theme) -> Hsla {
        t.color_or("TableHeader.bottomSeparatorColor", 0x1E1F22)
    }

    pub fn header_separator(t: &Theme) -> Hsla {
        t.color_or("TableHeader.separatorColor", 0x1E1F22)
    }
}

pub mod editor {
    use super::*;

    /// `EditorColorsScheme.getDefaultBackground`: the scheme's `TEXT` background, else white.
    pub fn background(t: &Theme) -> Hsla {
        crate::hsla(t.editor_scheme().default_background())
    }

    /// `EditorColorsScheme.getDefaultForeground`: the scheme's `TEXT` foreground, else black.
    pub fn foreground(t: &Theme) -> Hsla {
        crate::hsla(t.editor_scheme().default_foreground())
    }

    /// Text of the empty editor's hints (`EditorEmptyTextPainter`).
    pub fn empty_text_foreground(t: &Theme) -> Hsla {
        super::window::info_foreground(t)
    }

    pub fn empty_text_shortcut_foreground(t: &Theme) -> Hsla {
        t.color_or("Shortcut.foreground", 0xDFE1E5)
    }
}
