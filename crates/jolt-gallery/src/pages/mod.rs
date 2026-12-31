//! The gallery's pages. A new component of `jolt-ui` goes on one: a test asks for every module to be on a page, or in
//! `NOT_SHOWN` because there is nothing to see.

mod balloons;
mod buttons;
mod choices;
mod completion;
mod details;
mod dialogs;
mod documentation;
mod fields;
mod finder;
mod got_it;
mod jb_tabs;
mod labels;
mod lists;
mod panels;
mod plugins;
mod popups;
mod tags;
mod text;
mod theme;
mod trees;

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Pixels, Point, Render, SharedString, Styled as _, Window, div,
    px,
};
use jolt_ui::grid_layout_manager::Rectangle;
use jolt_ui::list_popup::{ListEntry, ListPopup, ListStyle, PopupWindow};
use jolt_ui::text_field::TextField;
use jolt_ui::text_metrics::centered;
use jolt_ui::{ActiveTheme as _, gui_form};

use crate::gallery::{Content, say};
use crate::source::{Module, modules};

pub struct Page {
    /// What the command line calls it.
    pub id: &'static str,
    pub name: &'static str,
    /// Its place in the tree. Pages of one group follow each other.
    pub group: &'static str,
    /// The modules of `jolt-ui` whose components it shows.
    pub modules: &'static [Module],
    pub make: fn(&mut Window, &mut App) -> Content,
}

const BUTTONS: &str = "Buttons";
const INPUTS: &str = "Inputs";
const LISTS: &str = "Lists and trees";
const POPUPS: &str = "Popups";
const DIALOGS: &str = "Dialogs";
const PANELS: &str = "Panels";
const TEXT: &str = "Text and icons";
const THEME: &str = "Theme";

macro_rules! page {
    ($id:literal, $name:literal, $group:expr, [$($module:literal),*], $make:path) => {
        Page { id: $id, name: $name, group: $group, modules: modules![$($module),*], make: $make }
    };
}

pub const PAGES: &[Page] = &[
    page!("buttons", "Buttons", BUTTONS, ["button", "disclosure_button"], buttons::buttons),
    page!("action-buttons", "Action buttons", BUTTONS, ["action_button", "action_button_with_text"], buttons::action_buttons),
    page!("toolbars", "Toolbars", BUTTONS, ["action_toolbar", "toolbar_decorator"], buttons::toolbars),
    page!("floating-toolbars", "Floating toolbars", BUTTONS, ["floating_toolbar", "hint_toolbar"], buttons::floating_toolbars),
    page!("toolbar-combos", "Main toolbar buttons", BUTTONS, ["toolbar_combo"], buttons::toolbar_combos),
    page!("other-buttons", "Other buttons", BUTTONS, ["segmented_button", "pill_button", "on_off_button"], buttons::other_buttons),
    page!("tags", "Tags that can be removed", BUTTONS, ["tag_button", "tag_row", "inplace_button"], tags::tags),
    page!("plugin-parts", "Parts of plugin pages", BUTTONS, ["plugin_button", "tag", "rating", "count"], plugins::plugins),
    page!("links", "Links", BUTTONS, ["link_label", "browser_link", "hyperlink_label", "drop_down_link", "linked_label"], buttons::links),
    page!("checkboxes", "Check boxes and radio buttons", INPUTS, ["checkbox", "marked_label"], choices::checkboxes),
    page!("combo-boxes", "Combo boxes", INPUTS, ["combo_box", "combo_box_button", "combo_box_label"], choices::combo_boxes),
    page!("multi-select", "Multi-select combo boxes", INPUTS, ["multi_select_combo_box"], choices::multi_select),
    page!("slider", "Slider", INPUTS, ["slider"], choices::slider),
    page!("rating", "Rating", INPUTS, ["rating_field", "rating_block"], choices::rating),
    page!(
        "text-fields",
        "Text fields",
        INPUTS,
        [
            "text_field",
            "expandable_field",
            "text_area",
            "text_rows",
            "form",
            "browse_field",
            "int_text_field",
            "value_field",
            "path_insertion",
            "spinner"
        ],
        fields::text_fields
    ),
    page!(
        "search-fields",
        "Search fields",
        INPUTS,
        ["search_field", "search_history", "field_extensions", "search_text_area", "filter_component", "regex_help"],
        fields::search_fields
    ),
    page!("path-field", "Path field", INPUTS, ["path_field", "path_completion"], fields::path_field),
    page!("dates", "Dates", INPUTS, ["date_picker", "calendar_pane"], fields::dates),
    page!(
        "color-fields",
        "Color fields",
        INPUTS,
        ["color_panel", "color_picker/mod", "pipette", "color_chooser", "color_selection", "check_box_with_color"],
        fields::colors
    ),
    page!("tree", "Tree", LISTS, ["tree", "multiline_cell", "speed_search", "error_stripe"], trees::tree),
    page!("tree-table", "Tree table", LISTS, ["tree_table"], trees::tree_table),
    page!("checkbox-tree", "Check box tree", LISTS, ["checkbox_tree"], trees::checkbox_tree),
    page!("list", "List", LISTS, ["jb_list", "list_filter", "elements_chooser", "check_box_list", "lcr_row"], lists::list),
    page!("finder", "Lists side by side", LISTS, ["finder_panel"], finder::finder),
    page!("table", "Table", LISTS, ["table", "table_header", "table_sorting", "row_dragging"], lists::table),
    page!("editable-table", "Editable table", LISTS, ["editable_table", "row_table", "order_panel"], lists::editable_table),
    page!("menus", "Menus", POPUPS, ["popup_menu", "floating_menu_bar", "menu_bar"], popups::menus),
    page!("list-popups", "List popups", POPUPS, ["list_popup", "popup_window"], popups::list_popups),
    page!("completion", "Completion", POPUPS, ["lookup_popup"], completion::completion),
    page!(
        "documentation",
        "Documentation",
        POPUPS,
        ["highlight_hover_popup", "documentation_pane", "documentation_font_size"],
        documentation::documentation
    ),
    page!("tooltips", "Tooltips", POPUPS, ["help_tooltip", "help_topics", "validation_popup", "expandable_items"], popups::tooltips),
    page!("hints", "Editor hints", POPUPS, ["editor_hint", "parameter_info"], balloons::hints),
    page!("balloons", "Balloons", POPUPS, ["balloon", "tool_window_balloon", "label_balloon"], balloons::balloons),
    page!("action-info", "Presentation popups", POPUPS, ["action_info_popup"], popups::action_info),
    page!("got-it", "Got It tooltips", POPUPS, ["got_it_tooltip"], got_it::got_it),
    page!("rename-popup", "Rename popup", POPUPS, ["rename_popup"], balloons::rename_popup),
    page!("notifications", "Notifications", POPUPS, ["notification_balloon"], balloons::notifications),
    page!("dialogs", "Dialogs", DIALOGS, ["dialog", "alert_dialog", "input_dialog", "progress_dialog", "window_header"], dialogs::dialogs),
    page!("wizard", "Dialogs with steps", DIALOGS, ["wizard"], dialogs::wizard),
    page!("input-popup", "Input popup", DIALOGS, ["input_popup"], dialogs::input_popup),
    page!("forms", "Forms", DIALOGS, ["form_layout", "titled_separator"], dialogs::forms),
    page!("progress", "Progress", DIALOGS, ["progress_bar", "spinning_icon", "shimmer_label"], dialogs::progress),
    page!("loading", "Loading overlay", DIALOGS, ["loading_decorator"], dialogs::loading),
    page!("skeleton", "Loading skeleton", DIALOGS, ["editor_skeleton"], dialogs::skeleton),
    page!("tabs", "Tabs", PANELS, ["content_tab", "content_tab_strip", "islands_tab"], panels::tabs),
    page!("jb-tabs", "Tabs with actions", PANELS, ["jb_tabs"], jb_tabs::jb_tabs),
    page!("tabbed-panes", "Tabbed panes", PANELS, ["tabbed_pane"], panels::tabbed_panes),
    page!("breadcrumbs", "Breadcrumbs", PANELS, ["breadcrumbs"], panels::breadcrumbs),
    page!("splitter", "Splitter", PANELS, ["splitter", "folding_splitter", "expand_stripe_button"], panels::splitter),
    page!("details", "Details pages", PANELS, ["details_component", "master_details", "named_page", "named_items"], details::details),
    page!("sliding-panel", "Sliding panel", PANELS, ["sliding_panel"], panels::sliding_panel),
    page!("scroll-bars", "Scroll bars", PANELS, ["scrollbar", "latching_scroll", "gradient_viewport"], panels::scroll_bars),
    page!("inline-banners", "Inline banners", PANELS, ["inline_banner"], panels::inline_banners),
    page!("banners", "Banners and titles", PANELS, ["editor_notification_panel", "title_panel"], panels::banners),
    page!("empty-text", "Empty text", PANELS, ["status_text"], panels::empty_text),
    page!("labels", "Labels with a state", TEXT, ["error_label", "status_panel", "diff_status", "text_with_progress"], labels::labels),
    page!(
        "text",
        "Text",
        TEXT,
        [
            "colored_text",
            "copyable_label",
            "multi_line_label",
            "rich_label",
            "selectable_text",
            "wrapped_text",
            "text_effect",
            "shortcut_text",
            "keymap_text"
        ],
        text::text
    ),
    page!("software-list", "List of software", TEXT, ["software_list"], text::software_list),
    page!("icons", "Icons", TEXT, ["icon", "user_icon", "bookmark_icon", "text_icon", "avatar_icon", "badge"], text::icons),
    page!("colors", "Colors", THEME, ["theme", "current_theme"], theme::colors),
    page!("shadows", "Shadows", THEME, ["shadow"], theme::shadows),
];

/// What the sections of controls with letters say.
const LETTERS: &str = "Alt and the underlined letter press a control; the underlines show while Alt is held.";

/// The modules without a page, and why.
#[cfg(test)]
const NOT_SHOWN: &[(&str, &str)] = &[
    ("advanced_settings", "settings"),
    ("animator", "timing"),
    ("answers", "waiting for what a worker answers"),
    ("application_activation", "whether the application has the focus"),
    ("clipboard", "the clipboard"),
    ("copied_rows", "copying the selected rows of lists, tables and trees"),
    ("closest_match", "picks what a search selects"),
    ("color_util", "arithmetic on colors"),
    ("component_popup", "a popup window for a component of its caller's own"),
    ("darcula", "colors of the classic themes"),
    ("date_format", "text"),
    ("drag_image", "shows only during a drag: drag a tool window's button in Jolt"),
    ("easing", "timing"),
    ("files", "what fields know of the files that paths name"),
    ("focus_order", "the order Tab goes in, where a component lists it"),
    ("focus_scope", "keeps Tab inside of a view"),
    ("fonts", "loads the fonts"),
    ("grid_layout_manager", "lays forms out"),
    ("gui_form", "places a laid out form's components: the progress dialog is one"),
    ("hover", "which hover a component shows"),
    ("hover_rest", "keeps what is beside an open menu from showing hovers"),
    ("html", "reads HTML"),
    ("ide_scale", "the zoom of the IDE"),
    ("ide_tooltip", "a balloon at the mouse, whose content its owner has"),
    ("integer_metrics", "text metrics"),
    ("java2d", "paints as Java 2D does"),
    ("keep_popup", "keeps a menu open for its toggles"),
    ("list_selection", "which rows are selected"),
    ("mnemonic", "is on the pages of buttons and check boxes"),
    ("press", "which presses count on buttons and links, and how buttons look meanwhile"),
    ("mouse_drag", "scrolls texts, lists and tables while something is dragged out of them"),
    ("owned_window", "keeps a window over its owner"),
    ("random_input", "input for tests"),
    ("shares", "shares out a row that is too narrow for its parts"),
    ("oklab", "mixes colors"),
    ("show_hide_animator", "says how much shows of something that fades"),
    ("size_aware", "tells a component its size"),
    ("text_drag", "shows only while text is dragged from an editor: drag some into the find bar in Jolt"),
    ("text_metrics", "measures text"),
    ("tree_state", "saves which nodes are expanded"),
    ("text_moves", "where keys and presses take the caret of a text"),
    ("type_ahead", "typing the start of an item in lists and combo boxes"),
    ("ui_settings", "settings"),
    ("drop_target", "what trees and tables that rows are dropped on share"),
    ("uniform_list", "the rows of trees, lists and tables"),
    ("unported", "the mark on what doesn't work yet"),
    ("wheel", "the mouse wheel"),
    ("window_mouse", "the mouse outside of a component"),
    ("words", "word boundaries"),
];

pub fn find(id: &str) -> Option<&'static Page> {
    PAGES.iter().find(|page| page.id == id)
}

/// A label in the middle of all the room there is, on a field's background or none.
struct CenteredText(SharedString, bool);

impl Render for CenteredText {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (text, on_field) = (self.0.clone(), self.1);
        jolt_ui::size_aware(move |size, window, cx| {
            let label = gui_form::label_size(&text, window, cx);
            let x = centered(size.width.into(), label.width as f32) as i32;
            let bounds = Rectangle { x, y: 0, width: label.width, height: f32::from(size.height) as i32 };
            let room = div().relative().size_full().children(gui_form::label(text, Some(bounds), cx));
            if on_field { room.bg(cx.theme().color_or("TextField.background", 0x191A1C)) } else { room }
        })
    }
}

/// A view in a room of this size.
fn sized<V: Render>(width: f32, height: f32, view: &Entity<V>) -> gpui::Div {
    div().w(px(width)).h(px(height)).child(view.clone())
}

/// A value that a specimen changes when it is used.
fn kept<T>(value: T) -> Rc<Cell<T>> {
    Rc::new(Cell::new(value))
}

/// Changes it, and shows that.
fn set<T>(value: &Rc<Cell<T>>, to: T, window: &mut Window) {
    value.set(to);
    window.refresh();
}

/// Opens a list at a place in the window, or with its bottom at `ListStyle::above` where it doesn't fit below.
fn open_list(
    title: Option<SharedString>,
    entries: Vec<ListEntry>,
    at: Point<Pixels>,
    style: ListStyle,
    window: &Window,
    choose: impl FnOnce(SharedString, &mut App) + 'static,
    cx: &mut App,
) {
    let list = cx.new(|cx| ListPopup::new(title, entries, cx).with_style(style));
    let height = px(list.read(cx).size_for_window(window, cx).height);
    // Popups are placed on the screen.
    let owner = window.bounds().origin;
    let mut origin = owner + at;
    let screen = window.display(cx).map(|display| display.visible_bounds().bottom());
    if let (Some(above), Some(bottom)) = (style.above, screen)
        && origin.y + height > bottom
    {
        origin.y = owner.y + px(above) - height;
    }
    let choose = |chosen: Option<SharedString>, cx: &mut App| {
        if let Some(chosen) = chosen {
            choose(chosen, cx);
        }
    };
    // It stays until a choice, Escape or a click elsewhere closes it.
    std::mem::forget(PopupWindow::open_popup(list, origin, window, choose, cx));
}

/// What [`open_list`] does with a choice that changes nothing.
fn say_choice(chosen: SharedString, cx: &mut App) {
    say(format!("Chose {chosen}"), cx);
}

/// A text field with a text.
fn text_field(text: &str, cx: &mut App) -> Entity<TextField> {
    cx.new(|cx| {
        let mut field = TextField::new(cx);
        field.set_text(text, cx);
        // Where a `JTextField` made with a text has it.
        field.move_to_end(cx);
        field
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// The modules that `jolt-ui` declares.
    fn declared() -> BTreeSet<&'static str> {
        let modules = include_str!("../../../jolt-ui/src/lib.rs").lines();
        modules.filter_map(|line| line.strip_prefix("pub mod ").or(line.strip_prefix("mod "))?.strip_suffix(';')).collect()
    }

    #[test]
    fn every_module_is_on_a_page() {
        let shown: BTreeSet<&str> = PAGES.iter().flat_map(|page| page.modules).map(|module| module.name.trim_end_matches("/mod")).collect();
        let not_shown: BTreeSet<&str> = NOT_SHOWN.iter().map(|(name, _)| *name).collect();
        let listed: BTreeSet<&str> = shown.union(&not_shown).copied().collect();
        let missing: Vec<_> = declared().difference(&listed).copied().collect();
        assert!(missing.is_empty(), "put these modules of jolt-ui on a page of the gallery, or in NOT_SHOWN: {missing:?}");
        let gone: Vec<_> = listed.difference(&declared()).copied().collect();
        assert!(gone.is_empty(), "jolt-ui has no such modules any more: {gone:?}");
        let both: Vec<_> = shown.intersection(&not_shown).copied().collect();
        assert!(both.is_empty(), "on a page, so not in NOT_SHOWN: {both:?}");
    }

    #[test]
    fn pages_have_names_of_their_own() {
        let ids: BTreeSet<&str> = PAGES.iter().map(|page| page.id).collect();
        assert_eq!(ids.len(), PAGES.len());
    }

    #[test]
    fn groups_stay_together() {
        let mut groups: Vec<&str> = PAGES.iter().map(|page| page.group).collect();
        groups.dedup();
        assert_eq!(groups.len(), groups.iter().collect::<BTreeSet<_>>().len());
    }

    #[test]
    fn every_page_says_what_it_shows() {
        for module in PAGES.iter().flat_map(|page| page.modules) {
            assert!(!module.documentation().is_empty(), "jolt_ui::{} has no documentation", module.name);
        }
    }
}
