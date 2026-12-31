// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/bigPopup/ShowFilterAction.java
// - platform/lang-impl/src/com/intellij/ide/actions/searcheverywhere/SearchEverywhereFiltersAction.java
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/ChooseByNameFilterConfiguration.java
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/GotoFileConfiguration.java
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/SearchEverywhereConfiguration.java

//! What a tab's Filter button leaves out of the results, and its popup: a check box for each file
//! type (Files) or source (All), and buttons that check all, none or the others.

use std::collections::BTreeSet;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, IntoElement, ParentElement as _, Pixels, Render, Styled as _, Subscription, Window,
    WindowHandle, div, px, size,
};
use jolt_settings::{AppProperties, ProjectProperties};
use jolt_ui::ActiveTheme;
use jolt_ui::button::{self, Button};
use jolt_ui::elements_chooser::{self, Element, ElementsChooser, MarksChanged};
use jolt_ui::window_mouse::{WindowMouse, resize_zones};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::{ACTIONS, ALL, CLASSES, FILES, SYMBOLS, SearchEverywhere, TEXT, ide_message};

/// `ShowFilterAction.getDimensionServiceKey`.
const DIMENSION_KEY: &str = "ShowFilterAction_Filter_Popup";
/// `setMinSize`.
const MIN_SIZE: gpui::Size<f32> = gpui::Size { width: 200., height: 200. };
/// `FlowLayout`'s gaps around and between the buttons.
const BUTTON_GAP: f32 = 5.;
/// The configurations' `filteredOutFileTypeNames`.
const HIDDEN_FILE_TYPES: &str = "GotoFileConfiguration";
/// Classes and Symbols share it.
const HIDDEN_LANGUAGES: &str = "GotoClassSymbolConfiguration";
const HIDDEN_SOURCES: &str = "SearchEverywhereConfiguration";

/// The names a tab leaves out: the file types of Files and the languages of Classes and Symbols, saved for
/// the project, or the sources of All, saved for all projects.
#[derive(Clone, Default)]
pub(super) struct Hidden {
    pub file_types: BTreeSet<String>,
    pub languages: BTreeSet<String>,
    pub sources: BTreeSet<String>,
}

impl Hidden {
    pub fn load(root: &MachinePath) -> Self {
        let names = |saved: Option<serde_json::Value>| saved.and_then(|names| serde_json::from_value(names).ok()).unwrap_or_default();
        Self {
            file_types: names(ProjectProperties::get(root, HIDDEN_FILE_TYPES)),
            languages: names(ProjectProperties::get(root, HIDDEN_LANGUAGES)),
            sources: names(AppProperties::get(HIDDEN_SOURCES)),
        }
    }

    fn of_tab(&self, tab: &str) -> &BTreeSet<String> {
        match tab {
            ALL => &self.sources,
            CLASSES | SYMBOLS => &self.languages,
            _ => &self.file_types,
        }
    }

    /// `SearchEverywhereFiltersAction.isActive`: whether something there is to show is left out.
    pub fn is_active(&self, tab: &str, cx: &App) -> bool {
        let hidden = self.of_tab(tab);
        has_filter(tab) && !hidden.is_empty() && choices(tab, cx).iter().any(|(name, _)| hidden.contains(*name))
    }

    /// Leaves out these names and shows the others.
    pub fn set(&mut self, tab: &str, names: BTreeSet<String>, root: &MachinePath) {
        let value = serde_json::json!(names);
        match tab {
            ALL => {
                AppProperties::set(HIDDEN_SOURCES, value);
                self.sources = names;
            }
            CLASSES | SYMBOLS => {
                ProjectProperties::set(root, HIDDEN_LANGUAGES, value);
                self.languages = names;
            }
            _ => {
                ProjectProperties::set(root, HIDDEN_FILE_TYPES, value);
                self.file_types = names;
            }
        }
    }
}

/// The tabs with something to filter by.
pub(super) fn has_filter(tab: &str) -> bool {
    matches!(tab, ALL | FILES | CLASSES | SYMBOLS)
}

/// What a tab can leave out: each name as saved, and how it shows.
fn choices(tab: &str, cx: &App) -> Vec<(&'static str, Element)> {
    if tab == ALL {
        // `SeAllFilterEditor.getFilterTypesAction`: the providers by their names.
        let mut sources = [
            (ACTIONS, "search.everywhere.group.name.actions"),
            (FILES, "search.everywhere.group.name.files"),
            (CLASSES, ""),
            (SYMBOLS, "search.everywhere.group.name.symbols"),
            (TEXT, "search.everywhere.group.name"),
        ]
        .map(|(id, key)| {
            let text = match id {
                TEXT => super::find_message(key, cx),
                CLASSES => "Classes".to_owned(),
                _ => ide_message(key, cx),
            };
            (id, Element { text: text.into(), marked: true, ..Default::default() })
        });
        sources.sort_by(|(_, a), (_, b)| a.text.cmp(&b.text));
        return sources.into();
    }
    // `LanguageRef.forAllLanguages`, as files of Jolt's types can be in one.
    let filters_languages = matches!(tab, CLASSES | SYMBOLS);
    crate::file_type::all()
        .into_iter()
        .filter(|file_type| !filters_languages || file_type.is_language())
        .map(|file_type| {
            let icon = Some(crate::file_type::icon_of(file_type).into());
            (file_type.name, Element { text: file_type.display_name.into(), icon, marked: true, ..Default::default() })
        })
        .collect()
}

/// The open popup, as its owner keeps it.
pub(super) struct OpenFilter {
    /// None while the window opens.
    window: Option<WindowHandle<FilterPopup>>,
    root: MachinePathBuf,
    _changed: Subscription,
}

impl OpenFilter {
    /// The popup's window goes, its size kept (`setDimensionServiceKey`).
    pub fn close(self, cx: &mut App) {
        let Some(handle) = self.window else { return };
        cx.defer(move |cx| {
            handle
                .update(cx, |_, window, cx| {
                    jolt_settings::window_state::store(&self.root, DIMENSION_KEY, window, window, cx);
                    window.remove_window();
                })
                .ok();
        });
    }
}

struct FilterPopup {
    chooser: Entity<ElementsChooser>,
    mouse: Entity<WindowMouse>,
}

/// `createFilterPanel`'s preferred size: the buttons' row is wider than the table.
fn preferred_size(window: &Window, cx: &App) -> gpui::Size<f32> {
    let buttons: f32 = button_labels(cx).iter().map(|label| Button::width(label, window, cx) + BUTTON_GAP).sum();
    let table = elements_chooser::PREFERRED_SIZE;
    size((buttons + BUTTON_GAP).max(table.width), table.height + buttons_height(cx))
}

fn buttons_height(cx: &App) -> f32 {
    button::height(cx) + 2. * BUTTON_GAP
}

fn button_labels(cx: &App) -> [String; 3] {
    ["all", "none", "invert"].map(|name| ide_message(&format!("big.popup.filter.button.{name}"), cx))
}

impl SearchEverywhere {
    /// `ShowFilterAction.showPopup`, under the button at `button`.
    pub(super) fn show_filter(&mut self, button: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab_id();
        let hidden = self.hidden.of_tab(tab);
        let (names, elements): (Vec<_>, Vec<_>) =
            choices(tab, cx).into_iter().map(|(name, element)| (name, Element { marked: !hidden.contains(name), ..element })).unzip();
        let chooser = cx.new(|cx| ElementsChooser::new(elements, cx).unfocusable(cx));
        let changed = cx.subscribe(&chooser, move |this, chooser, _: &MarksChanged, cx| {
            let marks = chooser.read(cx).marks();
            let hidden = names.iter().zip(marks).filter(|(_, marked)| !marked).map(|(name, _)| (*name).to_owned()).collect();
            this.set_hidden(hidden, cx);
        });
        let root = self.source.root().to_owned();
        let saved = jolt_settings::window_state::restore(&root, DIMENSION_KEY, window, cx).map(|(_, bounds)| bounds.size.map(f32::from));
        let size = saved.unwrap_or_else(|| preferred_size(window, cx)).max(&MIN_SIZE);
        // `defaultPointUnderneathOf`: an action button's popup isn't aligned by content.
        let origin = window.bounds().origin + gpui::point(button.left() + px(2.), button.bottom());
        let origin = jolt_ui::popup_window::fitted(origin, size, window, cx);
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(origin, size.map(px)))),
            display_id: window.display(cx).map(|display| display.id()),
            titlebar: None,
            // `setFocusable(false)`.
            focus: false,
            kind: jolt_ui::popup_window::kind(window),
            is_movable: false,
            // The window manager resizes it on Linux (`window_mouse`).
            is_resizable: cfg!(target_os = "linux"),
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            window_min_size: Some(MIN_SIZE.map(px)),
            ..Default::default()
        };
        self.filter_popup = Some(OpenFilter { window: None, root: root, _changed: changed });
        let id = chooser.entity_id();
        self.filter_chooser = Some(id);
        let task = cx.open_window(options, move |window, cx| {
            let border = jolt_ui::popup_window::default_border(cx);
            jolt_ui::popup_window::configure(window, jolt_ui::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
            jolt_ui::popup_window::make_unfocusable(window);
            cx.new(|cx| FilterPopup { chooser, mouse: cx.new(|_| WindowMouse::default()) })
        });
        cx.spawn(async move |this, cx| {
            let Ok(handle) = task.await else { return };
            let kept = this.update(cx, |this, _| match &mut this.filter_popup {
                Some(open) if this.filter_chooser == Some(id) => {
                    open.window = Some(handle);
                    true
                }
                _ => false,
            });
            // Closed while its window opened.
            if !kept.unwrap_or(false) {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            }
        })
        .detach();
        cx.notify();
    }

    /// Closes the filter's popup; whether it was open.
    pub(super) fn close_filter(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.filter_popup.take() else { return false };
        open.close(cx);
        cx.notify();
        true
    }

    /// The tab's filter leaves out these names now, and the search runs again.
    pub(super) fn set_hidden(&mut self, names: BTreeSet<String>, cx: &mut Context<Self>) {
        let root = self.source.root().to_owned();
        self.hidden.set(self.tab_id(), names, &root);
        self.search(cx);
    }
}

impl Render for FilterPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let height = f32::from(window.viewport_size().height);
        // `BoxLayout`: both parts can grow, the table without a limit, so it takes all the extra
        // room but the pixel its share is rounded down by.
        let extra = (height - elements_chooser::PREFERRED_SIZE.height - buttons_height(cx)).max(0.);
        let table_height = (height - extra).max(buttons_height(cx)) - buttons_height(cx) + (extra - 1.).max(0.);
        // `FlowLayout.moveComponents`: the buttons of the first row centered, half a pixel dropped.
        let row_width = f32::from(window.viewport_size().width) - 2. * BUTTON_GAP;
        let widths = button_labels(cx).map(|label| Button::width(&label, window, cx));
        let taken = widths.into_iter().fold(0., |taken, width| {
            let end = if taken > 0. { taken + BUTTON_GAP + width } else { width };
            if end <= row_width { end } else { taken }
        });
        let buttons_x = BUTTON_GAP + ((row_width - taken) / 2.).floor();
        let actions: [fn(&mut ElementsChooser, &mut Context<ElementsChooser>); 3] =
            [|chooser, cx| chooser.set_all_marked(true, cx), |chooser, cx| chooser.set_all_marked(false, cx), ElementsChooser::invert];
        let buttons = button_labels(cx).into_iter().zip(actions).enumerate().map(|(index, (label, action))| {
            let chooser = self.chooser.clone();
            Button::new(("filter", index), label).focusable(false).on_click(move |_, _, cx| chooser.update(cx, action))
        });
        div()
            .relative()
            .size_full()
            .bg(theme.color_or("Panel.background", 0x2B2D30))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
            .child(div().w_full().h(px(table_height)).child(self.chooser.clone()))
            .child(
                div()
                    .w_full()
                    .h(px(buttons_height(cx)))
                    .overflow_hidden()
                    // `FlowLayout`: the buttons without room go to a row below, which is cut off.
                    .pt(px(BUTTON_GAP))
                    .pl(px(buttons_x))
                    .flex()
                    .flex_wrap()
                    .content_start()
                    .items_start()
                    .gap(px(BUTTON_GAP))
                    .children(buttons),
            )
            .child(resize_zones(&self.mouse, MIN_SIZE))
    }
}
