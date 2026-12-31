//! gpui building blocks in IntelliJ's design language.
//!
//! [`Theme`] is the active theme as a gpui global, [`current_theme`] reads the values each part of
//! the UI needs (the equivalent of `JBUI.CurrentTheme`), and the components draw with them.

mod action_button;
pub mod action_button_with_text;
pub mod action_info_popup;
pub mod action_toolbar;
pub mod advanced_settings;
pub mod alert_dialog;
pub mod animator;
pub mod answers;
pub mod application_activation;
pub mod avatar_icon;
pub mod badge;
pub mod balloon;
pub mod bookmark_icon;
pub mod breadcrumbs;
pub mod browse_field;
pub mod browser_link;
pub mod button;
pub mod calendar_pane;
pub mod check_box_list;
pub mod check_box_with_color;
pub mod checkbox;
pub mod checkbox_tree;
pub mod clipboard;
mod closest_match;
pub mod color_chooser;
pub mod color_panel;
pub mod color_picker;
pub mod color_selection;
pub mod color_util;
pub mod colored_text;
pub mod combo_box;
pub mod combo_box_button;
pub mod combo_box_label;
pub mod component_popup;
pub mod content_tab;
pub mod content_tab_strip;
mod copied_rows;
pub mod copyable_label;
pub mod count;
pub mod current_theme;
pub mod darcula;
pub mod date_format;
pub mod date_picker;
pub mod details_component;
pub mod dialog;
pub mod diff_status;
pub mod disclosure_button;
pub mod documentation_font_size;
pub mod documentation_pane;
pub mod drag_image;
pub mod drop_down_link;
mod drop_target;
pub mod editor_notification_panel;
pub mod editor_skeleton;
pub mod elements_chooser;
pub mod error_label;
pub mod error_stripe;
pub mod expand_stripe_button;
pub mod expandable_field;
pub mod expandable_items;
pub mod field_extensions;
pub mod files;
pub mod filter_component;
pub mod finder_panel;
pub mod floating_menu_bar;
pub mod floating_toolbar;
pub mod focus_order;
pub mod focus_scope;
pub mod folding_splitter;
pub mod fonts;
pub mod form;
pub mod form_layout;
pub mod got_it_tooltip;
pub mod gradient_viewport;
pub mod grid_layout_manager;
pub mod gui_form;
pub mod help_tooltip;
pub mod help_topics;
pub mod highlight_hover_popup;
pub mod hint_toolbar;
pub mod hover;
mod hover_rest;
pub mod html;
pub mod hyperlink_label;
pub use help_tooltip::with_help;
pub mod easing;
pub mod editable_table;
pub mod editor_hint;
mod icon;
pub mod ide_scale;
pub mod ide_tooltip;
pub mod inline_banner;
pub mod inplace_button;
pub mod input_dialog;
pub mod input_popup;
pub mod int_text_field;
pub mod integer_metrics;
pub mod islands_tab;
pub mod java2d;
pub mod jb_list;
pub mod jb_tabs;
pub mod keep_popup;
pub mod keymap_text;
pub mod label_balloon;
pub mod latching_scroll;
pub mod lcr_row;
pub mod link_label;
pub mod linked_label;
pub mod list_filter;
pub mod list_popup;
pub mod list_selection;
pub mod loading_decorator;
pub mod lookup_popup;
pub mod marked_label;
pub mod master_details;
pub mod menu_bar;
pub mod mnemonic;
pub mod mouse_drag;
pub mod multi_line_label;
pub mod multi_select_combo_box;
pub mod multiline_cell;
pub mod rename_popup;
pub use jolt_util::name_matcher;
pub mod named_items;
pub mod named_page;
pub mod notification_balloon;
pub mod oklab;
pub mod on_off_button;
pub mod order_panel;
pub mod owned_window;
pub mod parameter_info;
pub mod path_completion;
pub mod path_field;
pub mod path_insertion;
pub mod pill_button;
pub mod pipette;
pub mod plugin_button;
pub mod popup_menu;
pub mod popup_window;
pub mod press;
pub mod progress_bar;
pub mod progress_dialog;
#[cfg(feature = "test-support")]
pub mod random_input;
pub mod rating;
pub mod rating_block;
pub mod rating_field;
pub mod regex_help;
pub mod rich_label;
pub mod row_dragging;
pub mod row_table;
pub mod scrollbar;
pub mod search_field;
pub mod search_history;
pub mod search_text_area;
pub mod segmented_button;
pub mod selectable_text;
pub mod shadow;
pub mod shares;
pub mod shimmer_label;
pub mod shortcut_text;
pub mod show_hide_animator;
pub mod size_aware;
pub mod slider;
pub mod sliding_panel;
pub use size_aware::size_aware;
pub mod software_list;
pub mod speed_search;
pub mod spinner;
pub mod spinning_icon;
pub mod splitter;
pub mod status_panel;
pub mod status_text;
pub mod tabbed_pane;
pub mod table;
pub mod table_header;
pub mod table_sorting;
pub mod tag;
pub mod tag_button;
pub mod tag_row;
pub mod text_area;
pub mod text_drag;
pub mod text_effect;
pub mod text_field;
pub mod text_icon;
pub mod text_metrics;
mod text_moves;
mod text_rows;
pub mod text_with_progress;
pub mod title_panel;
pub mod titled_separator;
pub mod tool_window_balloon;
pub mod toolbar_combo;
pub mod toolbar_decorator;
pub mod tree;
pub mod tree_state;
pub mod tree_table;
// Kept close to gpui's source, whose own lints allow these.
mod theme;
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
mod type_ahead;
mod ui_settings;
pub mod uniform_list;
pub mod unported;
pub mod user_icon;
pub mod validation_popup;
pub mod value_field;
pub mod wheel;
pub mod window_header;
pub mod window_mouse;
pub mod wizard;
pub mod words;
pub mod wrapped_text;

pub use action_button::{ActionButton, live_indicator, on_press_with_bounds, warning_badge, with_bounds, with_bounds_and_press};
pub use action_button_with_text::ActionButtonWithText;

/// Runs the IntelliJ action with this id (from a menu or the keymap). The focused component gets
/// it first and handles the ids it implements.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = jolt, no_json)]
pub struct PerformAction {
    pub id: gpui::SharedString,
}

/// The action that opens the menu of what has the focus, where a popup about its selection goes (`ShowPopupMenuAction`).
pub const SHOW_CONTEXT_MENU: &str = "ShowPopupMenu";

pub use drop_target::DropPlace;
pub use icon::{Icon, IconRow, drawing, drawing_in, icon, icon_of_size, icon_row, png_image, scratch_icon};
pub use jolt_icons::expui as icons;
pub use jolt_theme::{Insets, Size};
pub use jolt_util::strings;
pub use row_dragging::RowDrops;
pub use text_metrics::FontMetrics;
pub use theme::{ActiveTheme, ColorSchemes, SchemesOfThemes, Theme, edges, editor_font, hsla, styled_editor_font};
pub use ui_settings::UiSettings;

use gpui::{App, Hsla, IntoElement, ParentElement, Styled, div};

/// Loads the bundled fonts and makes `theme_id` the active theme, or the one that stands in for it. Call once at startup.
pub fn init(theme_id: &str, cx: &mut App) -> Result<(), jolt_theme::ThemeError> {
    application_activation::init(cx);
    hover_rest::init(cx);
    drag_image::init();
    fonts::load(cx);
    scrollbar::watch_style(cx);
    combo_box::bind_keys(cx);
    dialog::bind_keys(cx);
    alert_dialog::bind_keys(cx);
    help_tooltip::hide_on_actions(cx);
    Theme::set(jolt_theme::theme_to_use(theme_id), cx)
}

/// A toolbar separator (`ActionToolbarImpl.MySeparator`) among buttons outside an
/// [`action_toolbar::ActionToolbar`], such as a tool window header's.
/// Draws the window again once this draw is over. A layout measured while drawing (a canvas's
/// prepaint) asks for this: gpui ignores `Window::refresh` while drawing, which would leave the
/// layout stale until the next input event.
pub fn refresh_after_draw(window: &gpui::Window, cx: &mut App) {
    let handle = window.window_handle();
    cx.defer(move |cx| {
        handle.update(cx, |_, window, _| window.refresh()).ok();
    });
}

pub fn toolbar_separator(theme: &Theme) -> impl IntoElement {
    toolbar_separator_sized(gpui::px(action_toolbar::BUTTON_HEIGHT), theme)
}

/// The separator of an [`action_toolbar::ActionToolbar`], laid out like a button `height` tall:
/// its line from 2 pixels below the button's top to 3 above the bottom of the 24 pixel
/// `getSeparatorHeight`, 20 pixels.
pub fn toolbar_separator_sized(height: gpui::Pixels, theme: &Theme) -> impl IntoElement {
    separator_line(height, gpui::px(24. - 2. - 2.), theme)
}

fn separator_line(height: gpui::Pixels, line: gpui::Pixels, theme: &Theme) -> impl IntoElement {
    div().w(gpui::px(7.)).h(height).flex_none().relative().child(
        div().absolute().left(gpui::px(3.)).top(gpui::px(2.)).w(gpui::px(1.)).h(line).bg(current_theme::action_button::separator(theme)),
    )
}

/// A one pixel line, `vertical` or horizontal.
pub fn separator(color: Hsla, vertical: bool) -> impl IntoElement {
    let line = div().flex_none().bg(color);
    if vertical { line.w(gpui::px(1.)).h_full() } else { line.h(gpui::px(1.)).w_full() }
}
