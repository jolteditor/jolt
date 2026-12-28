// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/AppearanceConfigurable.kt
// - platform/platform-impl/src/com/intellij/ide/ui/AppearanceOptionsTopHitProvider.kt
// - platform/editor-ui-api/src/com/intellij/ide/ui/UISettingsState.kt (the defaults)
// - platform/editor-ui-api/src/com/intellij/ide/ui/MainMenuDisplayMode.kt

//! Appearance & Behavior | Appearance (`AppearanceConfigurable`): the theme, the editor color
//! scheme, the UI font, and the UI options, tree, tool window, presentation and antialiasing
//! groups. The theme and the custom font are applied; the other options are kept for when Jolt
//! uses them.

use gpui::{
    App, AppContext as _, BorrowAppContext as _, Context, Entity, EventEmitter, Focusable as _, Global, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Window, div, px,
};
use jolt_ui::button::Button;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{self, ComboBox, ComboBoxEvent};
use jolt_ui::form::context_help_for;
use jolt_ui::ide_scale::IdeScale;
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::validation_popup::ValidationTooltip;
use jolt_ui::{ActiveTheme, ColorSchemes, Theme};

use serde_json::{Map, Value};

use super::color_scheme::{ColorSchemesModel, ColorSchemesPanel};
use super::{GoToPage, tool_window_preview};
use crate::font_families::{self, FontList};
use crate::form::{COLUMNS_GAP, Cell, Row, SMALL_GAP, SMALL_ROW_GAP, layout};
use crate::text::{control_text, message, text};
use crate::theme_sync::ThemeSync;

const IDE: &str = "messages.IdeBundle";
/// `UISettings` font sizes (`UIUtil.getStandardFontSizes`).
const FONT_SIZES: &[&str] = &["8", "9", "10", "11", "12", "14", "16", "18", "20", "22", "24", "26", "28", "36", "48", "72"];
/// `IdeScaleTransformer.Settings.validatePercentScaleInput` for the presentation mode's scale: the scale, or what is wrong.
fn parse_presentation_scale(percent: &str, cx: &App) -> Result<i32, SharedString> {
    let Some(scale) = IdeScale::parse(percent) else {
        return Err(text(IDE, "presentation.mode.ide.scale.wrong.number.message", &[], cx));
    };
    if IdeScale::is_in_presentation_range(scale) {
        return Ok(scale);
    }
    let (least, most) = IdeScale::PRESENTATION_RANGE;
    let key = "presentation.mode.ide.scale.out.of.range.number.message.format";
    Err(text(IDE, key, &[&least.to_string(), &most.to_string()], cx))
}

/// The kinds of antialiasing offered (`AntialiasingType`): macOS has no subpixel one (`canUseSubpixelAAForIDE`).
fn antialiasing_types() -> &'static [&'static str] {
    if cfg!(target_os = "macos") { &["Greyscale", "No antialiasing"] } else { &["Subpixel", "Greyscale", "No antialiasing"] }
}

/// The UI options (`UISettingsState`), with IntelliJ's defaults.
#[derive(Clone, PartialEq)]
pub struct AppearanceOptions {
    pub different_tool_window_background: bool,
    pub compact_mode: bool,
    pub full_path_in_title: bool,
    pub project_colors_in_toolbar: bool,
    pub keep_popups_for_toggles: bool,
    pub dnd_with_alt: bool,
    pub smooth_scrolling: bool,
    pub mnemonics_in_controls: bool,
    pub mnemonics_in_menu: bool,
    pub icons_in_menus: bool,
    pub indent_guides: bool,
    pub smaller_indents: bool,
    pub tool_window_bars: bool,
    pub tool_window_names: bool,
    /// How wide the tool window bars are while they show the names (`toolWindowLeftSideCustomWidth`,
    /// `toolWindowRightSideCustomWidth`), none without them.
    pub left_bar_width: u32,
    pub right_bar_width: u32,
    pub left_layout: bool,
    pub right_layout: bool,
    pub widescreen_layout: bool,
    pub remember_sizes: bool,
    /// The navigation bar's options, which its menu sets (`NavbarLocationGroup`).
    pub navigation_bar: bool,
    pub navigation_bar_location: NavBarLocation,
    /// `UISettings.mainMenuDisplayMode`, where the system has no menu bar.
    pub main_menu: MainMenuMode,
    pub members_in_navigation_bar: bool,
    /// `UISettings.showNewMainToolbar`, which View | Appearance | Toolbar sets.
    pub main_toolbar: bool,
    /// `UISettings.showStatusBar`, which View | Appearance | Status Bar sets.
    pub status_bar: bool,
    /// The status bar's widgets turned on or off by id, where that isn't what their factories
    /// say (`StatusBarState.widgets`).
    pub status_bar_widgets: std::collections::BTreeMap<String, bool>,
    /// The places of the widgets that were dragged to another one (`StatusBarState.widgetOrder`).
    pub status_bar_widget_order: std::collections::BTreeMap<String, usize>,
}

/// `NavBarLocation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavBarLocation {
    Top,
    Bottom,
}

/// `MainMenuDisplayMode`: where a window has the main menu, on Windows and Linux.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MainMenuMode {
    #[default]
    UnderButton,
    /// Its names are in the main toolbar, as many as there is room for.
    Merged,
    /// It has a row of its own above the main toolbar.
    Separate,
}

impl MainMenuMode {
    /// In the order they are offered.
    pub const ALL: [Self; 3] = [Self::UnderButton, Self::Merged, Self::Separate];

    /// Its name in the settings.
    pub fn name(self) -> &'static str {
        match self {
            Self::UnderButton => "under_button",
            Self::Merged => "merged",
            Self::Separate => "separate",
        }
    }

    /// `MainMenuDisplayMode.description`.
    pub fn text(self, cx: &App) -> SharedString {
        let key = match self {
            Self::UnderButton => "main.menu.under.hamburger.description",
            Self::Merged => "main.menu.merged.description",
            Self::Separate => "main.menu.separate.toolbar.description",
        };
        text("messages.CoreBundle", key, &[], cx)
    }
}

impl Default for AppearanceOptions {
    fn default() -> Self {
        Self {
            different_tool_window_background: false,
            compact_mode: false,
            full_path_in_title: false,
            project_colors_in_toolbar: true,
            keep_popups_for_toggles: true,
            dnd_with_alt: false,
            smooth_scrolling: true,
            mnemonics_in_controls: true,
            // `disableMnemonics` defaults to true on macOS.
            mnemonics_in_menu: !cfg!(target_os = "macos"),
            icons_in_menus: true,
            indent_guides: false,
            smaller_indents: false,
            tool_window_bars: true,
            tool_window_names: false,
            left_bar_width: 0,
            right_bar_width: 0,
            left_layout: false,
            right_layout: false,
            widescreen_layout: false,
            remember_sizes: false,
            navigation_bar: true,
            navigation_bar_location: NavBarLocation::Bottom,
            main_menu: MainMenuMode::default(),
            members_in_navigation_bar: true,
            main_toolbar: true,
            status_bar: true,
            status_bar_widgets: Default::default(),
            status_bar_widget_order: Default::default(),
        }
    }
}

impl Global for AppearanceOptions {}

/// The key of `remember_sizes`. Not `remember_sizes`, which was saved as on before it had any effect.
const REMEMBER_SIZES: &str = "remember_size_for_each_tool_window";

impl AppearanceOptions {
    /// `ResizeStripeManager.applyShowNames`: turning the tool windows' names on or off, which gives the bars their first width.
    pub fn show_tool_window_names(&mut self, on: bool) {
        const WIDTH: u32 = 59;
        self.tool_window_names = on;
        self.left_bar_width = if on { WIDTH } else { 0 };
        self.right_bar_width = self.left_bar_width;
    }

    /// These options as the page has them, with the bars' widths as they are now, which aren't on the page.
    fn on_top_of(&self, current: &Self) -> Self {
        let mut options = self.clone();
        if options.tool_window_names != current.tool_window_names {
            options.show_tool_window_names(options.tool_window_names);
        } else {
            (options.left_bar_width, options.right_bar_width) = (current.left_bar_width, current.right_bar_width);
        }
        options
    }

    pub fn to_json(&self) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("different_tool_window_background".into(), Value::Bool(self.different_tool_window_background));
        map.insert("compact_mode".into(), Value::Bool(self.compact_mode));
        map.insert("full_path_in_title".into(), Value::Bool(self.full_path_in_title));
        map.insert("project_colors_in_toolbar".into(), Value::Bool(self.project_colors_in_toolbar));
        map.insert("keep_popups_for_toggles".into(), Value::Bool(self.keep_popups_for_toggles));
        map.insert("dnd_with_alt".into(), Value::Bool(self.dnd_with_alt));
        map.insert("smooth_scrolling".into(), Value::Bool(self.smooth_scrolling));
        map.insert("mnemonics_in_controls".into(), Value::Bool(self.mnemonics_in_controls));
        map.insert("mnemonics_in_menu".into(), Value::Bool(self.mnemonics_in_menu));
        map.insert("icons_in_menus".into(), Value::Bool(self.icons_in_menus));
        map.insert("indent_guides".into(), Value::Bool(self.indent_guides));
        map.insert("smaller_indents".into(), Value::Bool(self.smaller_indents));
        map.insert("tool_window_bars".into(), Value::Bool(self.tool_window_bars));
        map.insert("tool_window_names".into(), Value::Bool(self.tool_window_names));
        map.insert("left_tool_window_bar_width".into(), Value::from(self.left_bar_width));
        map.insert("right_tool_window_bar_width".into(), Value::from(self.right_bar_width));
        map.insert("left_layout".into(), Value::Bool(self.left_layout));
        map.insert("right_layout".into(), Value::Bool(self.right_layout));
        map.insert("widescreen_layout".into(), Value::Bool(self.widescreen_layout));
        map.insert(REMEMBER_SIZES.into(), Value::Bool(self.remember_sizes));
        map.insert("navigation_bar".into(), Value::Bool(self.navigation_bar));
        let location = if self.navigation_bar_location == NavBarLocation::Top { "top" } else { "bottom" };
        map.insert("navigation_bar_location".into(), Value::String(location.into()));
        map.insert("main_menu".into(), Value::String(self.main_menu.name().into()));
        map.insert("members_in_navigation_bar".into(), Value::Bool(self.members_in_navigation_bar));
        map.insert("main_toolbar".into(), Value::Bool(self.main_toolbar));
        map.insert("status_bar".into(), Value::Bool(self.status_bar));
        let widgets = self.status_bar_widgets.iter().map(|(id, on)| (id.clone(), Value::Bool(*on))).collect();
        map.insert("status_bar_widgets".into(), Value::Object(widgets));
        let order = self.status_bar_widget_order.iter().map(|(id, place)| (id.clone(), Value::from(*place))).collect();
        map.insert("status_bar_widget_order".into(), Value::Object(order));
        map
    }

    /// The options in `map`, IntelliJ's defaults for those missing.
    pub fn from_json(map: &Map<String, Value>) -> Self {
        let mut options = Self::default();
        if let Some(value) = map.get("different_tool_window_background").and_then(Value::as_bool) {
            options.different_tool_window_background = value;
        }
        if let Some(value) = map.get("navigation_bar").and_then(Value::as_bool) {
            options.navigation_bar = value;
        }
        if map.get("navigation_bar_location").and_then(Value::as_str) == Some("top") {
            options.navigation_bar_location = NavBarLocation::Top;
        }
        if let Some(name) = map.get("main_menu").and_then(Value::as_str) {
            options.main_menu = MainMenuMode::ALL.into_iter().find(|mode| mode.name() == name).unwrap_or_default();
        }
        if let Some(value) = map.get("members_in_navigation_bar").and_then(Value::as_bool) {
            options.members_in_navigation_bar = value;
        }
        if let Some(value) = map.get("main_toolbar").and_then(Value::as_bool) {
            options.main_toolbar = value;
        }
        if let Some(value) = map.get("status_bar").and_then(Value::as_bool) {
            options.status_bar = value;
        }
        if let Some(widgets) = map.get("status_bar_widgets").and_then(Value::as_object) {
            options.status_bar_widgets = widgets.iter().filter_map(|(id, on)| Some((id.clone(), on.as_bool()?))).collect();
        }
        if let Some(order) = map.get("status_bar_widget_order").and_then(Value::as_object) {
            let places = order.iter().filter_map(|(id, place)| Some((id.clone(), place.as_u64()? as usize)));
            options.status_bar_widget_order = places.collect();
        }
        if let Some(value) = map.get("compact_mode").and_then(Value::as_bool) {
            options.compact_mode = value;
        }
        if let Some(value) = map.get("full_path_in_title").and_then(Value::as_bool) {
            options.full_path_in_title = value;
        }
        if let Some(value) = map.get("project_colors_in_toolbar").and_then(Value::as_bool) {
            options.project_colors_in_toolbar = value;
        }
        if let Some(value) = map.get("keep_popups_for_toggles").and_then(Value::as_bool) {
            options.keep_popups_for_toggles = value;
        }
        if let Some(value) = map.get("dnd_with_alt").and_then(Value::as_bool) {
            options.dnd_with_alt = value;
        }
        if let Some(value) = map.get("smooth_scrolling").and_then(Value::as_bool) {
            options.smooth_scrolling = value;
        }
        if let Some(value) = map.get("mnemonics_in_controls").and_then(Value::as_bool) {
            options.mnemonics_in_controls = value;
        }
        if let Some(value) = map.get("mnemonics_in_menu").and_then(Value::as_bool) {
            options.mnemonics_in_menu = value;
        }
        if let Some(value) = map.get("icons_in_menus").and_then(Value::as_bool) {
            options.icons_in_menus = value;
        }
        if let Some(value) = map.get("indent_guides").and_then(Value::as_bool) {
            options.indent_guides = value;
        }
        if let Some(value) = map.get("smaller_indents").and_then(Value::as_bool) {
            options.smaller_indents = value;
        }
        if let Some(value) = map.get("tool_window_bars").and_then(Value::as_bool) {
            options.tool_window_bars = value;
        }
        if let Some(value) = map.get("tool_window_names").and_then(Value::as_bool) {
            options.tool_window_names = value;
            let width = |key: &str| map.get(key).and_then(Value::as_u64).and_then(|width| u32::try_from(width).ok()).unwrap_or(0);
            options.left_bar_width = width("left_tool_window_bar_width");
            options.right_bar_width = width("right_tool_window_bar_width");
        }
        if let Some(value) = map.get("left_layout").and_then(Value::as_bool) {
            options.left_layout = value;
        }
        if let Some(value) = map.get("right_layout").and_then(Value::as_bool) {
            options.right_layout = value;
        }
        if let Some(value) = map.get("widescreen_layout").and_then(Value::as_bool) {
            options.widescreen_layout = value;
        }
        if let Some(value) = map.get(REMEMBER_SIZES).and_then(Value::as_bool) {
            options.remember_sizes = value;
        }
        options
    }
}

/// The custom UI font (`overrideLafFonts`, `fontFace`, `fontSize`).
#[derive(Clone, PartialEq)]
struct CustomFont {
    enabled: bool,
    family: SharedString,
    size: SharedString,
}

impl CustomFont {
    fn current(theme: &Theme) -> Self {
        let size = f32::from(theme.ui_font_size).to_string().into();
        Self { enabled: theme.has_custom_font(), family: theme.ui_font_family.clone(), size }
    }
}

pub struct AppearancePage {
    theme: Entity<ComboBox>,
    scheme: Entity<ColorSchemesPanel>,
    font_family: Entity<ComboBox>,
    font_size: Entity<ComboBox>,
    families: Vec<SharedString>,
    custom_font: bool,
    /// The editor color schemes, which the Color Scheme pages edit too.
    schemes: Entity<ColorSchemesModel>,
    /// The popup of one of the two settings buttons.
    menu: Option<jolt_ui::list_popup::PopupChain>,
    options: AppearanceOptions,
    /// `MainMenuDisplayMode.entries`, where a window has the main menu.
    main_menu: Option<Entity<ComboBox>>,
    zoom: Entity<ComboBox>,
    zoom_error: ValidationTooltip,
    antialiasing_ide: Entity<ComboBox>,
    antialiasing_editor: Entity<ComboBox>,
    /// The page's width, which the group titles' lines reach.
    width: f32,
    /// The width the rows need (the panel's preferred width), from the last layout.
    preferred_width: f32,
    /// The theme combo's themes, by id, in its order; "Get More Themes…" follows them.
    theme_ids: Vec<&'static str>,
    _subscriptions: Vec<Subscription>,
}

/// The theme combo's items (`LafComboBoxModelWrapper`): the shown themes' names in their groups,
/// then "Get More Themes…"; and which start a group, with a line above them (`LafManagerImpl.getLookAndFeelCellRenderer`).
fn theme_items(cx: &mut App) -> (Vec<&'static str>, Vec<SharedString>, Vec<(usize, SharedString)>) {
    let groups = jolt_theme::shown_themes(jolt_theme::Os::current());
    let mut lines = Vec::new();
    let mut count = 0;
    for group in &groups {
        count += group.len();
        lines.push((count, SharedString::default()));
    }
    let themes: Vec<_> = groups.into_iter().flatten().collect();
    let ids = themes.iter().map(|theme| theme.id).collect();
    let mut names: Vec<SharedString> = themes.into_iter().map(|theme| theme.name.into()).collect();
    names.push(message(IDE, "link.get.more.themes", cx));
    (ids, names, lines)
}

const PREFERRED_THEME: &str = "preferred.theme.text";
const PREFERRED_SCHEME: &str = "preferred.editor.color.scheme.text";
/// The preferred editor color schemes' groups, for the dark and the light theme.
const PREFERRED_SCHEMES: [(&str, bool); 2] =
    [("preferred.editor.color.scheme.dark.header", true), ("preferred.editor.color.scheme.light.header", false)];
/// What the ids of the preferred themes and schemes start with, for the dark and the light ones.
const THEME_FOR: [&str; 2] = ["theme for dark:", "theme for light:"];
const SCHEME_FOR: [&str; 2] = ["scheme for dark:", "scheme for light:"];

fn ide_text(key: &str, cx: &App) -> SharedString {
    crate::text::text(IDE, key, &[], cx)
}

/// `PreferredLafAndSchemeAction` and its groups: the themes and the editor color schemes for a dark and a light system.
fn preferred_entries(group: Option<&str>, cx: &App) -> Vec<ListEntry> {
    let sync = ThemeSync::get(cx);
    let of = |ids: [&str; 2], dark: bool, name: &str| format!("{}{name}", ids[usize::from(!dark)]);
    let next = |key: &'static str| ListEntry::Item(ListItem::new(key, ide_text(key, cx)).submenu(true));
    let os = jolt_theme::Os::current();
    match group {
        None => vec![next(PREFERRED_THEME), next(PREFERRED_SCHEME)],
        // `PreferredLafAction`.
        Some(PREFERRED_THEME) => {
            let themes: Vec<_> = jolt_theme::shown_themes(os).into_iter().flatten().collect();
            let mut entries = Vec::new();
            for (key, dark) in [("preferred.theme.dark.header", true), ("preferred.theme.light.header", false)] {
                entries.push(ListEntry::Header(ide_text(key, cx)));
                let shown = themes.iter().filter(|theme| theme.dark == dark);
                entries.extend(shown.map(|theme| {
                    let item = ListItem::new(of(THEME_FOR, dark, theme.id), theme.name.clone());
                    ListEntry::Item(item.toggle(sync.theme(dark) == theme.id))
                }));
            }
            entries.push(ListEntry::Separator);
            // No plugins to get yet.
            let more = "link.get.more.themes";
            entries.push(ListEntry::Item(ListItem::new(more, ide_text(more, cx)).enabled(false).unported()));
            entries
        }
        // `PreferredEditorColorSchemeAction`.
        Some(PREFERRED_SCHEME) => PREFERRED_SCHEMES.map(|(key, _)| next(key)).to_vec(),
        Some(group) => {
            let Some((_, dark)) = PREFERRED_SCHEMES.into_iter().find(|(key, _)| *key == group) else { return Vec::new() };
            let preferred = sync.scheme(dark, cx);
            let mut entries = Vec::new();
            for group in ColorSchemes::shown(cx) {
                // The user's own have a title, which a group's popup shows in its line.
                entries.push(match group.custom {
                    true => ListEntry::Header(ide_text("combobox.list.custom.section.title", cx)),
                    false => ListEntry::Separator,
                });
                entries.extend(group.schemes.into_iter().map(|scheme| {
                    let item = ListItem::new(of(SCHEME_FOR, dark, &scheme.name), scheme.shown);
                    ListEntry::Item(item.toggle(preferred == scheme.name))
                }));
            }
            jolt_ui::list_popup::trim_separators(entries)
        }
    }
}

/// `LafToggleAction.setSelected`, `SchemeToggleAction.setSelected`.
fn prefer(id: SharedString, cx: &mut App) {
    let mut sync = ThemeSync::get(cx);
    let name = |ids: [&str; 2], dark: bool| id.strip_prefix(ids[usize::from(!dark)]).map(str::to_owned);
    for dark in [true, false] {
        if let Some(theme) = name(THEME_FOR, dark) {
            *(if dark { &mut sync.preferred_dark } else { &mut sync.preferred_light }) = theme;
        } else if let Some(scheme) = name(SCHEME_FOR, dark) {
            *(if dark { &mut sync.preferred_dark_scheme } else { &mut sync.preferred_light_scheme }) = Some(scheme);
        }
    }
    cx.set_global(sync);
    crate::theme_sync::sync(cx);
    crate::save(cx);
}

impl EventEmitter<GoToPage> for AppearancePage {}

impl AppearancePage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let theme_id = cx.theme().id().to_owned();
        let (theme_ids, theme_names, groups) = theme_items(cx);
        let selected = theme_ids.iter().position(|id| *id == theme_id).unwrap_or(0);
        let theme = cx.new(|cx| {
            let mut combo = ComboBox::new(theme_names, selected, cx);
            combo.set_list_popup();
            combo.set_separators(groups);
            combo
        });
        let schemes = ColorSchemesModel::shared(cx);
        let scheme = cx.new(|cx| ColorSchemesPanel::new(true, cx));
        let custom = CustomFont::current(cx.theme());
        let families = font_families::names(FontList::Interface, Some(&custom.family), false, cx);
        let family_index = families.iter().position(|family| *family == custom.family).unwrap_or(0);
        let font_family = cx.new(|cx| {
            let mut combo = ComboBox::new(families.clone(), family_index, cx);
            font_families::set_up_list(&mut combo, FontList::Interface, &families, cx);
            combo.set_enabled(custom.enabled, cx);
            combo
        });
        // `fontSizeComboBox`: editable, over `UIUtil.getStandardFontSizes`.
        let font_size = cx.new(|cx| {
            let mut combo = ComboBox::editable(FONT_SIZES.iter().map(|size| SharedString::from(*size)).collect(), &custom.size, cx);
            combo.set_enabled(custom.enabled, cx);
            combo
        });
        let percents = IdeScale::options_of(true).iter().map(|percent| SharedString::from(format!("{percent}%"))).collect();
        let shown = format!("{}%", IdeScale::get(cx).presentation);
        let zoom = cx.new(|cx| ComboBox::editable(percents, &shown, cx));
        let aa: Vec<SharedString> = antialiasing_types().iter().map(|name| SharedString::from(*name)).collect();
        let antialiasing_ide = cx.new(|cx| ComboBox::new(aa.clone(), 0, cx));
        // `createAAListCellRenderer(true)`: its items are in the editor's font.
        let editor_font = (cx.theme().editor_font(), cx.theme().editor_font_size);
        let antialiasing_editor = cx.new(|cx| {
            let mut combo = ComboBox::new(aa, 0, cx);
            combo.set_item_font(editor_font.0, editor_font.1);
            combo
        });
        let mut subscriptions: Vec<_> = [&font_family, &font_size, &zoom, &antialiasing_ide, &antialiasing_editor]
            .into_iter()
            .map(|combo| cx.subscribe(combo, |_, _, _: &ComboBoxEvent, cx| cx.notify()))
            .collect();
        subscriptions.push(cx.observe(&zoom, |page, _, cx| page.zoom_changed(cx)));
        let options = cx.try_global::<AppearanceOptions>().cloned().unwrap_or_default();
        let main_menu = jolt_ui::window_header::has_main_menu(cx).then(|| {
            let texts = MainMenuMode::ALL.map(|mode| mode.text(cx)).to_vec();
            let selected = MainMenuMode::ALL.iter().position(|mode| *mode == options.main_menu).unwrap_or(0);
            cx.new(|cx| {
                let mut combo = ComboBox::new(texts, selected, cx);
                combo.set_default_renderer();
                combo
            })
        });
        if let Some(combo) = &main_menu {
            subscriptions.push(cx.subscribe(combo, |page, combo, _: &ComboBoxEvent, cx| {
                page.options.main_menu = MainMenuMode::ALL[combo.read(cx).selected()];
                cx.notify();
            }));
        }
        subscriptions.push(cx.observe_global::<IdeScale>(Self::follow_scale));
        subscriptions.push(cx.subscribe(&theme, |page, _, _: &ComboBoxEvent, cx| page.switch_theme(cx)));
        subscriptions.push(cx.observe_global::<Theme>(Self::theme_changed));
        subscriptions.push(cx.subscribe(&scheme, |_, _, event: &GoToPage, cx| cx.emit(GoToPage(event.0))));
        subscriptions.push(cx.observe(&schemes, |_, _, cx| cx.notify()));
        Self {
            theme,
            scheme,
            font_family,
            font_size,
            families,
            custom_font: custom.enabled,
            schemes,
            menu: None,
            options,
            main_menu,
            zoom,
            zoom_error: Default::default(),
            antialiasing_ide,
            antialiasing_editor,
            width: 0.,
            preferred_width: 0.,
            theme_ids,
            _subscriptions: subscriptions,
        }
    }

    /// The theme chosen is used at once (`lafProperty.afterChange`); "Get More Themes…" is no theme, and keeps the one in use.
    fn switch_theme(&mut self, cx: &mut Context<Self>) {
        let chosen = self.theme_ids.get(self.theme.read(cx).selected()).copied();
        cx.defer(move |cx| {
            let id = chosen.map_or_else(|| cx.theme().id().to_owned(), str::to_owned);
            if let Err(error) = Theme::set(&id, cx) {
                log::error!("cannot load theme {id:?}: {error}");
            }
            crate::save(cx);
            cx.refresh_windows();
        });
    }

    /// Shows the theme in use.
    fn theme_changed(&mut self, cx: &mut Context<Self>) {
        let id = cx.theme().id().to_owned();
        if let Some(index) = self.theme_ids.iter().position(|other| *other == id) {
            self.theme.update(cx, |combo, cx| combo.set_selected(index, cx));
        }
        cx.notify();
    }

    /// The popup of one of the settings buttons, under it (`ActionButton.showActionGroupPopup`).
    fn show_menu(
        &mut self,
        button: &gpui::Bounds<gpui::Pixels>,
        entries: impl Fn(Option<&str>, &App) -> Vec<ListEntry> + 'static,
        perform: impl Fn(SharedString, &mut App) + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let origin = window.bounds().origin + gpui::point(button.left() + px(crate::schemes_panel::UNDERNEATH_X), button.bottom());
        self.menu = Some(jolt_ui::list_popup::PopupChain::open_groups(entries, origin, window, perform, cx));
    }

    fn custom(&self, cx: &App) -> CustomFont {
        CustomFont {
            enabled: self.custom_font,
            family: self.families.get(self.font_family.read(cx).selected()).cloned().unwrap_or_default(),
            size: self.font_size.read(cx).selected_text(cx),
        }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    /// Takes effect at once (`onChanged`), unless it isn't a scale.
    fn zoom_changed(&mut self, cx: &mut Context<Self>) {
        let scale = parse_presentation_scale(&self.zoom.read(cx).item(cx), cx);
        self.zoom.update(cx, |zoom, cx| zoom.set_error(scale.is_err(), cx));
        let current = IdeScale::get(cx);
        if let Ok(presentation) = scale
            && presentation != current.presentation
        {
            IdeScale { presentation, ..current }.set(cx);
            crate::save(cx);
        }
    }

    /// `IdeScaleTransformer.Settings.followScale`.
    fn follow_scale(&mut self, cx: &mut Context<Self>) {
        let scale = IdeScale::get(cx).presentation;
        if IdeScale::parse(&self.zoom.read(cx).item(cx)) != Some(scale) {
            self.zoom.update(cx, |zoom, cx| {
                zoom.set_value(&format!("{scale}%"), cx);
                zoom.set_error(false, cx);
            });
        }
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        let theme = cx.theme();
        let custom = self.custom(cx);
        let current = CustomFont::current(theme);
        let font_modified =
            custom.enabled != current.enabled || (custom.enabled && (custom.family != current.family || custom.size != current.size));
        let zoom_modified = self.zoom.read(cx).item(cx) != format!("{}%", IdeScale::get(cx).presentation);
        self.schemes.read(cx).is_modified(cx) || font_modified || zoom_modified || {
            let current = cx.try_global::<AppearanceOptions>().cloned().unwrap_or_default();
            self.options.on_top_of(&current) != current
        }
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        // Enter commits its text before it presses OK (`ComboBox.MyEditor`).
        self.zoom.update(cx, |zoom, cx| zoom.commit_text(cx));
        self.zoom_changed(cx);
        let custom = self.custom(cx);
        // The theme stays, however dark or light the scheme is (`setShouldChangeLafIfNecessary(false)`).
        if self.schemes.read(cx).is_modified(cx) {
            self.schemes.update(cx, |schemes, cx| schemes.apply(false, cx));
        }
        let (family, size) = if custom.enabled {
            (custom.family.clone(), custom.size.parse::<f32>().unwrap_or(13.))
        } else {
            (SharedString::from(jolt_ui::fonts::UI_FONT_FAMILY), 13.)
        };
        cx.update_global::<Theme, _>(|theme, _| {
            theme.ui_font_family = family;
            theme.ui_font_size = px(size);
        });
        jolt_ui::fonts::detect_ui_fractional_metrics_again();
        self.options = self.options.on_top_of(&cx.try_global::<AppearanceOptions>().cloned().unwrap_or_default());
        cx.set_global(self.options.clone());
        cx.refresh_windows();
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.schemes.update(cx, |schemes, cx| schemes.reset(cx));
        let fresh = Self::new(cx);
        *self = fresh;
        cx.notify();
    }

    fn checkbox(
        &self,
        id: &'static str,
        key: &str,
        value: bool,
        set: fn(&mut AppearanceOptions, bool),
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Cell {
        // The mnemonic options' texts are in `KeyMapBundle`.
        let bundle = if key.starts_with("enable.mnemonic") { "messages.KeyMapBundle" } else { IDE };
        let text = control_text(bundle, key, cx);
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let check = CheckBox::new(id, text.clone(), value).unported_when(UNAPPLIED.contains(&id)).on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                set(&mut page.options, checked);
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(check, width).searchable(text)
    }
}

/// The options saved but not applied yet, marked as unported.
const UNAPPLIED: &[&str] = &["smooth"];

impl Render for AppearancePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let o = self.options.clone();
        let fill = self.width;

        // The theme row, in its own panel.
        let sync = message(IDE, "preferred.theme.autodetect.selector", cx);
        let smooth_help = message(IDE, "checkbox.smooth.scrolling.description", cx);
        let wide_help = message(IDE, "checkbox.widescreen.tool.window.layout.description", cx);
        let sync_width = CheckBox::width(&sync, window, cx);
        let theme_width = self.theme.read(cx).preferred_width(window, cx);
        // `FontComboBox`: eight times its height wide.
        let family_width = 8. * jolt_ui::combo_box::height(cx);
        self.font_family.update(cx, |combo, _| combo.set_width(family_width));
        // The size's, as every editable combo box's here, is the least a combo box has.
        let size_width = jolt_ui::combo_box::minimum_width(cx);
        self.font_size.update(cx, |combo, _| combo.set_width(size_width));
        // While syncing, the theme follows the system and its combo is disabled.
        let syncing = ThemeSync::get(cx).enabled;
        self.theme.update(cx, |combo, cx| combo.set_enabled(!syncing, cx));
        let page = cx.weak_entity();
        let sync_check = CheckBox::new("sync", sync.clone(), syncing).on_toggle(move |checked, _, cx| {
            let page = page.clone();
            // At once (`syncThemeProperty.afterChange`); a scheme chosen but not applied is given up.
            cx.defer(move |cx| {
                ThemeSync::set_enabled(checked, cx);
                crate::save(cx);
                let scheme = cx.theme().editor_scheme().name.clone();
                page.update(cx, |page, cx| {
                    if checked {
                        page.schemes.update(cx, |schemes, cx| schemes.select(&scheme, cx));
                    }
                    cx.notify();
                })
                .ok();
            });
        });
        let preferred = cx.weak_entity();
        let theme_row = Row::labeled(
            message(IDE, "combobox.look.and.feel", cx),
            vec![
                Cell::combo(self.theme.clone(), theme_width).searchable_items(items(&self.theme, cx)),
                Cell::checkbox(sync_check, sync_width).gap(SMALL_GAP).searchable(sync),
                // `LafManager.createSettingsToolbar`: `PreferredLafAndSchemeAction`, a popup group
                // enabled while the theme follows the system (`LafManager.autodetect`).
                Cell::toolbar(
                    jolt_ui::ActionButton::new("preferred-theme", "expui/general/settings.svg")
                        .dropdown(true)
                        .tooltip(message(IDE, "preferred.theme.and.editor.color.scheme.text", cx))
                        .disabled(!syncing)
                        .on_click_bounds(move |bounds, window, cx| {
                            preferred.update(cx, |page, cx| page.show_menu(bounds, preferred_entries, prefer, window, cx)).ok();
                        }),
                    cx,
                ),
            ],
        );
        let (theme_panel, theme_panel_width, theme_panel_height) = layout(vec![theme_row], None, window, cx);
        let mut theme_cell = Cell::new(theme_panel, theme_panel_width, theme_panel_height, crate::form::Padding::default(), None);
        theme_cell.is_panel = true;
        theme_cell.align_top = true;

        let schemes_width = self.scheme.read(cx).width(window, cx);
        let height = jolt_ui::combo_box::height(cx);
        let schemes = div().flex_none().w(px(schemes_width)).h(px(height)).child(self.scheme.clone());
        let mut schemes_cell = Cell::new(schemes, schemes_width, height, crate::form::Padding::default(), None);
        schemes_cell.is_panel = true;
        schemes_cell.align_top = true;

        let custom_text = message(IDE, "checkbox.override.default.laf.fonts", cx);
        let custom_width = CheckBox::width(&custom_text, window, cx);
        let page = cx.weak_entity();
        let custom = CheckBox::new("custom-font", custom_text.clone(), self.custom_font).on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                page.custom_font = checked;
                page.font_family.update(cx, |combo, cx| combo.set_enabled(checked, cx));
                page.font_size.update(cx, |combo, cx| combo.set_enabled(checked, cx));
                cx.notify();
            })
            .ok();
        });

        // The two-column groups share their first column's width.
        let left_column: Vec<Vec<Row>> = vec![
            vec![
                Row::new(vec![self.checkbox("compact", "checkbox.compact.mode", o.compact_mode, |o, v| o.compact_mode = v, window, cx)]),
                Row::comment(message(IDE, "checkbox.compact.mode.description", cx), true),
                Row::new(vec![self.checkbox(
                    "full-path",
                    "checkbox.full.paths.in.window.header",
                    o.full_path_in_title,
                    |o, v| o.full_path_in_title = v,
                    window,
                    cx,
                )]),
                Row::new(vec![self.checkbox(
                    "project-colors",
                    "checkbox.use.solution.colors.in.main.toolbar",
                    o.project_colors_in_toolbar,
                    |o, v| o.project_colors_in_toolbar = v,
                    window,
                    cx,
                )]),
                Row::comment_wrapped(&message(IDE, "text.use.solution.colors.in.main.toolbar", cx), 30, true, window, cx),
                Row::new(vec![self.checkbox(
                    "keep-popups",
                    "checkbox.keep.popups.for.toggles",
                    o.keep_popups_for_toggles,
                    |o, v| o.keep_popups_for_toggles = v,
                    window,
                    cx,
                )]),
            ],
            vec![Row::new(vec![self.checkbox(
                "indent-guides",
                "checkbox.show.tree.indent.guides",
                o.indent_guides,
                |o, v| o.indent_guides = v,
                window,
                cx,
            )])],
            vec![
                Row::new(vec![self.checkbox(
                    "tw-bars",
                    "checkbox.show.tool.window.bars",
                    o.tool_window_bars,
                    |o, v| o.tool_window_bars = v,
                    window,
                    cx,
                )]),
                Row::new(vec![self.checkbox(
                    "tw-names",
                    "checkbox.show.tool.window.names",
                    o.tool_window_names,
                    |o, v| o.tool_window_names = v,
                    window,
                    cx,
                )]),
                Row::new(vec![self.checkbox(
                    "tw-left",
                    "checkbox.left.toolwindow.layout",
                    o.left_layout,
                    |o, v| o.left_layout = v,
                    window,
                    cx,
                )]),
                Row::new(vec![self.checkbox(
                    "tw-right",
                    "checkbox.right.toolwindow.layout",
                    o.right_layout,
                    |o, v| o.right_layout = v,
                    window,
                    cx,
                )]),
                Row::new(vec![
                    self.checkbox(
                        "tw-wide",
                        "checkbox.widescreen.tool.window.layout",
                        o.widescreen_layout,
                        |o, v| o.widescreen_layout = v,
                        window,
                        cx,
                    )
                    .gap(SMALL_GAP),
                    Cell::icon(context_help_for("tw-wide-help", wide_help, window, cx)),
                ]),
                Row::new(vec![self.checkbox(
                    "tw-sizes",
                    "checkbox.remember.size.for.each.tool.window",
                    o.remember_sizes,
                    |o, v| o.remember_sizes = v,
                    window,
                    cx,
                )]),
            ],
        ];
        let right_column: Vec<Vec<Row>> = vec![
            vec![
                Row::new(vec![self.checkbox("dnd", "dnd.with.alt.pressed.only", o.dnd_with_alt, |o, v| o.dnd_with_alt = v, window, cx)]),
                Row::new(vec![
                    self.checkbox("smooth", "checkbox.smooth.scrolling", o.smooth_scrolling, |o, v| o.smooth_scrolling = v, window, cx)
                        .gap(SMALL_GAP),
                    Cell::icon(context_help_for("smooth-help", smooth_help, window, cx)),
                ]),
                Row::new(vec![self.checkbox(
                    "mnemonics-controls",
                    "enable.mnemonic.in.controls.check.box",
                    o.mnemonics_in_controls,
                    |o, v| o.mnemonics_in_controls = v,
                    window,
                    cx,
                )]),
                Row::new(vec![self.checkbox(
                    "mnemonics-menu",
                    "enable.mnemonic.in.menu.check.box",
                    o.mnemonics_in_menu,
                    |o, v| o.mnemonics_in_menu = v,
                    window,
                    cx,
                )]),
                Row::new(vec![self.checkbox(
                    "menu-icons",
                    "checkbox.show.icons.in.menu.items",
                    o.icons_in_menus,
                    |o, v| o.icons_in_menus = v,
                    window,
                    cx,
                )]),
            ],
            vec![Row::new(vec![self.checkbox(
                "smaller-indents",
                "checkbox.compact.tree.indents",
                o.smaller_indents,
                |o, v| o.smaller_indents = v,
                window,
                cx,
            )])],
            vec![],
        ];
        let mut columns: Vec<(Cell, Cell)> = left_column
            .into_iter()
            .zip(right_column)
            .map(|(left, right)| (Cell::panel(left, None, window, cx), Cell::panel(right, None, window, cx)))
            .collect();
        // Tool Windows: the layout preview at the right, top-aligned, following the options as
        // they change. A panel, it has no gaps above or below.
        if let Some((_, right)) = columns.get_mut(2) {
            let layout = tool_window_preview::Layout {
                wide_screen: o.widescreen_layout,
                left_split: o.left_layout,
                right_split: o.right_layout,
                bars: o.tool_window_bars,
                names: o.tool_window_names,
            };
            let preview = tool_window_preview::preview(layout, cx);
            let mut cell = Cell::new(preview, tool_window_preview::WIDTH, tool_window_preview::HEIGHT, Default::default(), None);
            cell.align_top = true;
            cell.is_panel = true;
            *right = cell;
        }
        let column_width = columns.iter().map(|(left, _)| left.width).fold(0., f32::max);
        let mut columns = columns.into_iter().map(|(mut left, right)| {
            left.width = column_width;
            Row::new(vec![left.gap(COLUMNS_GAP), right]).indent(1)
        });

        let main_menu = self.main_menu.clone().map(|combo| {
            let width = combo.read(cx).preferred_width(window, cx);
            let cell = Cell::combo(combo.clone(), width).searchable_items(items(&combo, cx));
            Row::labeled(message(IDE, "main.menu.combobox.label", cx), vec![cell])
                .indent(1)
                .top_gap(SMALL_ROW_GAP)
                .bottom_gap(SMALL_ROW_GAP)
        });
        let background = message(IDE, "background.image.button", cx);
        let background_width = Button::width(&background, window, cx);
        let zoom_width = self.zoom.read(cx).preferred_width(window, cx);
        let item = self.zoom.read(cx).item(cx);
        let wrong = parse_presentation_scale(&item, cx).err().map(|error| (error.to_string(), false));
        let error = self.zoom_error.over(wrong, self.zoom.focus_handle(cx), &item, combo_box::INSETS);
        let zoom = div().relative().size_full().child(self.zoom.clone()).child(error);
        let ide_width = self.antialiasing_ide.read(cx).preferred_width(window, cx);
        let editor_width = self.antialiasing_editor.read(cx).preferred_width(window, cx);
        // `twoColumnsRow`: the second column starts where the rows above have theirs.
        let ide_label = Cell::label(message(IDE, "label.text.antialiasing.scope.ide", cx), window, cx);
        let ide_combo = Cell::combo(self.antialiasing_ide.clone(), ide_width);
        let ide_visible = ide_width - ide_combo.padding.left - ide_combo.padding.right;
        let ide_gap = column_width - ide_label.width - jolt_ui::form_layout::COMPONENT_GAP - ide_visible + COLUMNS_GAP;
        let mut rows = vec![
            Row::new(vec![theme_cell]),
            Row::new(vec![schemes_cell]).indent(1),
            Row::new(vec![self.checkbox(
                "tool-window-background",
                "checkbox.different.toolwindow.background",
                o.different_tool_window_background,
                |o, v| o.different_tool_window_background = v,
                window,
                cx,
            )])
            .indent(1)
            .top_gap(SMALL_ROW_GAP),
            Row::comment(message(IDE, "different.toolwindow.background.comment", cx), true).indent(1),
            Row::new(vec![
                Cell::checkbox(custom, custom_width).gap(SMALL_GAP).searchable(custom_text),
                Cell::combo(self.font_family.clone(), family_width).searchable_items(items(&self.font_family, cx)),
                Cell::label_enabled(message(IDE, "label.font.size", cx), self.custom_font, window, cx),
                Cell::field(self.font_size.clone(), size_width).searchable_items(items(&self.font_size, cx)),
            ])
            .top_gap(SMALL_ROW_GAP),
            Row::group_rows_range(message(IDE, "group.ui.options", cx)),
            columns.next().expect("UI options"),
        ];
        rows.extend(main_menu);
        rows.extend([
            Row::new(vec![Cell::button(Button::new("background-image", background.clone()).unported(), background, background_width)])
                .indent(1),
            Row::group_rows_range("Tree Views"),
            columns.next().expect("tree views"),
            Row::group_rows_range(message(IDE, "group.window.options", cx)),
            columns.next().expect("tool windows"),
            Row::group(message(IDE, "group.presentation.mode", cx)),
            Row::labeled(
                message(IDE, "presentation.mode.ide.scale", cx),
                vec![Cell::field(zoom, zoom_width).searchable_items(items(&self.zoom, cx))],
            )
            .indent(1),
            Row::group_rows_range(message(IDE, "group.antialiasing.mode", cx)),
            Row::new(vec![
                ide_label,
                ide_combo.unported().gap(ide_gap).searchable_items(items(&self.antialiasing_ide, cx)),
                Cell::label(message(IDE, "label.text.antialiasing.scope.editor", cx), window, cx),
                Cell::combo(self.antialiasing_editor.clone(), editor_width)
                    .unported()
                    .searchable_items(items(&self.antialiasing_editor, cx)),
            ])
            .indent(1),
        ]);
        let (form, width, height) = layout(rows, Some(fill), window, cx);
        if width != self.preferred_width {
            self.preferred_width = width;
            cx.notify();
        }
        div().w(px(width.max(fill))).h(px(height)).child(form)
    }
}

/// A combo box's items, for the spotlight.
pub(crate) fn items(combo: &Entity<ComboBox>, cx: &App) -> Vec<SharedString> {
    combo.read(cx).items().to_vec()
}

/// The texts the page shows, for the settings search (`SearchUtil.collectSearchItemsForComponent`
/// takes labels, check boxes, buttons, titled separators and combo box items; comments are not
/// among them).
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    const KEYS: &[&str] = &[
        "combobox.look.and.feel",
        "preferred.theme.autodetect.selector",
        "combobox.editor.color.scheme",
        "checkbox.different.toolwindow.background",
        "checkbox.override.default.laf.fonts",
        "label.font.size",
        "group.ui.options",
        "checkbox.compact.mode",
        "checkbox.full.paths.in.window.header",
        "checkbox.use.solution.colors.in.main.toolbar",
        "checkbox.keep.popups.for.toggles",
        "background.image.button",
        "checkbox.show.tree.indent.guides",
        "checkbox.compact.tree.indents",
        "group.window.options",
        "checkbox.show.tool.window.bars",
        "checkbox.show.tool.window.names",
        "checkbox.left.toolwindow.layout",
        "checkbox.right.toolwindow.layout",
        "checkbox.widescreen.tool.window.layout",
        "checkbox.remember.size.for.each.tool.window",
        "dnd.with.alt.pressed.only",
        "checkbox.smooth.scrolling",
        "checkbox.show.icons.in.menu.items",
        "group.presentation.mode",
        "presentation.mode.ide.scale",
        "group.antialiasing.mode",
        "label.text.antialiasing.scope.ide",
        "label.text.antialiasing.scope.editor",
    ];
    let mut hits: Vec<SharedString> = KEYS.iter().map(|key| message(IDE, key, cx)).collect();
    for key in ["enable.mnemonic.in.controls.check.box", "enable.mnemonic.in.menu.check.box"] {
        hits.push(message("messages.KeyMapBundle", key, cx));
    }
    if jolt_ui::window_header::has_main_menu(cx) {
        hits.push(message(IDE, "main.menu.combobox.label", cx));
        hits.extend(MainMenuMode::ALL.map(|mode| mode.text(cx)));
    }
    hits.push("Tree Views".into());
    hits.extend(theme_items(cx).1);
    hits.extend(antialiasing_types().iter().map(|name| SharedString::from(*name)));
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_menus_place_is_kept() {
        for mode in MainMenuMode::ALL {
            let options = AppearanceOptions { main_menu: mode, ..AppearanceOptions::default() };
            assert_eq!(AppearanceOptions::from_json(&options.to_json()).main_menu, mode);
        }
        assert_eq!(AppearanceOptions::from_json(&Map::new()).main_menu, MainMenuMode::UnderButton);
    }
}
