// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/searchEverywhere/frontend/src/ui/SePopupContentPane.kt
// - platform/searchEverywhere/frontend/src/ui/SePopupHeaderPane.kt
// - platform/searchEverywhere/frontend/src/ui/SeTextField.kt
// - platform/searchEverywhere/frontend/src/SeFrontendService.kt (the popup's position)
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/components/TabbedPaneHeader.kt
// - platform/platform-impl/src/com/intellij/ui/searchComponents/ExtendableSearchTextField.kt
// - platform/lang-impl/src/com/intellij/ide/actions/searcheverywhere/HintHelper.kt
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.BigPopup)

//! Search Everywhere (`SePopupContentPane`): the tabs and their filter toolbar in the header, the
//! search field under it, and the results once there is something to search for.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement as _, Styled, Window, div, px,
};
use jolt_ui::ActionButton;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::field_extensions::Extension;
use jolt_ui::search_field::SearchFieldWithExtension;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::{ActiveTheme, FontMetrics};

/// `search.everywhere.new.minimum.width`.
const MIN_WIDTH: f32 = 700.;
/// `TabbedPane.tabHeight` (the Islands themes' 40), `BigPopup.tabInsets` (12 at each side),
/// `TabbedPane.tabContentMinWidth` (`IslandsUICustomization.calculateTabWidth`) and
/// `HeaderTabbedPaneUI.getTabLabelShiftY`.
const TAB_INSET: f32 = 12.;
const TAB_LABEL_SHIFT_Y: f32 = 1.;
/// `JBTabbedPane`'s tab label border (1 around).
const TAB_LABEL_BORDER: f32 = 1.;
/// `ExtendableSearchTextField.getPreferredSize`: at least 29 tall.
const FIELD_HEIGHT: f32 = 29.;
/// The search field's wrapper border (`JBUI.Borders.empty(3, 5)`).
const FIELD_WRAPPER_Y: f32 = 3.;
const FIELD_WRAPPER_X: f32 = 5.;
/// `CheckboxAction`'s check box: its empty right border.
const CHECKBOX_RIGHT: f32 = 9.;
/// `HintHelper`: the hint's insets, to line it up with the field's text.
const HINT_INSET: f32 = 3.;

/// A tab (`SeTab`): its id and name.
#[derive(Clone)]
pub(crate) struct Tab {
    pub id: &'static str,
    pub name: SharedString,
}

/// The tabs in their order (`SeTabsCustomizer`'s defaults with the providers IntelliJ has).
pub(crate) fn tabs() -> Vec<Tab> {
    [
        ("AllTab", "All"),
        ("ClassSearchEverywhereContributor", "Classes"),
        ("FileSearchEverywhereContributor", "Files"),
        ("SymbolSearchEverywhereContributor", "Symbols"),
        ("ActionSearchEverywhereContributor", "Actions"),
        ("TextSearchContributor", "Text"),
    ]
    .into_iter()
    .map(|(id, name)| Tab { id, name: name.into() })
    .collect()
}

gpui::actions!(search_everywhere, [NextTab, PreviousTab, SelectNext, SelectPrevious, OpenSelected, Close]);

const KEY_CONTEXT: &str = "SearchEverywhere";

/// The popup's keys: Tab and Shift+Tab switch tabs (`SearchEverywhereNextTab`, `PrevTab`), the
/// arrows move the selection, Enter opens it, Escape closes the popup.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        gpui::KeyBinding::new("tab", NextTab, Some(KEY_CONTEXT)),
        gpui::KeyBinding::new("shift-tab", PreviousTab, Some(KEY_CONTEXT)),
        gpui::KeyBinding::new("down", SelectNext, Some(KEY_CONTEXT)),
        gpui::KeyBinding::new("up", SelectPrevious, Some(KEY_CONTEXT)),
        gpui::KeyBinding::new("enter", OpenSelected, Some(KEY_CONTEXT)),
        gpui::KeyBinding::new("escape", Close, Some(KEY_CONTEXT)),
    ]);
}

/// `ModifierKeyDoubleClickHandler` for Shift: pressed, released, pressed and released again,
/// each within 300ms of the last, with no other modifier; a key just before the first press (under
/// 100ms) or between them spoils it.
#[derive(Default)]
pub(crate) struct DoubleShift {
    shift: bool,
    first_pressed: bool,
    first_released: bool,
    second_pressed: bool,
    last: Option<std::time::Instant>,
    other_key: Option<std::time::Instant>,
}

impl DoubleShift {
    const STEP: std::time::Duration = std::time::Duration::from_millis(300);
    const OTHER_KEY: std::time::Duration = std::time::Duration::from_millis(100);

    fn reset(&mut self) {
        self.first_pressed = false;
        self.first_released = false;
        self.second_pressed = false;
    }

    /// Another key went down.
    pub fn key_pressed(&mut self) {
        self.other_key = Some(std::time::Instant::now());
        self.reset();
    }

    /// The modifiers changed; whether that completes the gesture.
    pub fn modifiers_changed(&mut self, modifiers: gpui::Modifiers) -> bool {
        let now = std::time::Instant::now();
        let was = std::mem::replace(&mut self.shift, modifiers.shift);
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            self.reset();
            return false;
        }
        if was == modifiers.shift {
            return false;
        }
        if self.first_pressed && self.last.is_some_and(|last| now - last > Self::STEP) {
            self.reset();
        }
        if modifiers.shift {
            if !self.first_pressed {
                if self.other_key.is_some_and(|other| now - other < Self::OTHER_KEY) {
                    return false;
                }
                self.first_pressed = true;
            } else if self.first_released {
                self.second_pressed = true;
            } else {
                self.reset();
            }
        } else if self.first_pressed && !self.first_released {
            self.first_released = true;
        } else if self.second_pressed {
            self.reset();
            return true;
        } else {
            self.reset();
        }
        self.last = Some(now);
        false
    }
}

/// What opens a file the popup chose, in the project's window.
pub(crate) type OpenFile = std::rc::Rc<dyn Fn(std::path::PathBuf, &mut App)>;
/// Runs a chosen action in the window that opened the popup.
pub(crate) type PerformAction = std::rc::Rc<dyn Fn(SharedString, &mut App)>;

/// An action that matches the pattern (`GotoActionModel.MatchedValue`): its id, text, the menu
/// path it is under (`GotoActionModel.getGroupName`), its shortcut, whether it is enabled, how
/// well it matches and the text's matched ranges.
#[derive(Clone)]
struct ActionMatch {
    id: SharedString,
    text: String,
    location: String,
    shortcut: Option<SharedString>,
    enabled: bool,
    degree: i32,
    fragments: Vec<std::ops::Range<usize>>,
}

/// The main menu's actions with their menu paths (`GotoActionItemProvider`'s actions), each once.
fn menu_actions(cx: &App) -> Vec<(SharedString, String, String, Option<SharedString>)> {
    fn walk(
        entries: &[jolt_ui::popup_menu::MenuEntry],
        path: &mut Vec<String>,
        seen: &mut std::collections::HashSet<SharedString>,
        out: &mut Vec<(SharedString, String, String, Option<SharedString>)>,
    ) {
        for entry in entries {
            let jolt_ui::popup_menu::MenuEntry::Item(item) = entry else { continue };
            let text = item.text.replace('_', "").replace('&', "");
            match &item.submenu {
                Some(children) => {
                    path.push(text.trim_end_matches('\u{2026}').to_owned());
                    walk(children, path, seen, out);
                    path.pop();
                }
                None if !text.is_empty() && seen.insert(item.id.clone()) => {
                    out.push((item.id.clone(), text, path.join(" | "), item.shortcut.clone()));
                }
                None => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&jolt_ui::popup_menu::ActionGroups::entries("MainMenu", cx), &mut Vec::new(), &mut Default::default(), &mut out);
    out
}

/// A file that matches the pattern (`GotoFileModel`'s item): its path from the project's root,
/// its name, how well it matches, and the name's matched ranges.
#[derive(Clone)]
struct FileMatch {
    path: String,
    name: String,
    degree: i32,
    fragments: Vec<std::ops::Range<usize>>,
}

pub(crate) struct SearchEverywhere {
    tabs: Vec<Tab>,
    selected: usize,
    field: Entity<TextField>,
    include_non_project: bool,
    root: std::path::PathBuf,
    /// The project's files from its root, once listed.
    files: std::rc::Rc<std::cell::RefCell<Option<Vec<String>>>>,
    results: Vec<FileMatch>,
    /// The matching actions, listed after the files.
    actions: Vec<ActionMatch>,
    perform: PerformAction,
    /// The selected result.
    selection: usize,
    open_file: OpenFile,
}

impl Focusable for SearchEverywhere {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl SearchEverywhere {
    pub fn new(tab: &str, root: std::path::PathBuf, open_file: OpenFile, perform: PerformAction, cx: &mut Context<Self>) -> Self {
        let tabs = tabs();
        let selected = tabs.iter().position(|candidate| candidate.id == tab).unwrap_or(0);
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            // The results move on Up and Down, their groups on Page Up and Page Down.
            field.claim_keys(&["up", "down", "pageup", "pagedown"]);
            field
        });
        cx.subscribe(&field, |this, _, _: &TextFieldEvent, cx| this.search(cx)).detach();
        // The project's files, as the index would hold them: what git tracks and what it doesn't
        // ignore, or every file under the root outside a repository.
        let files: std::rc::Rc<std::cell::RefCell<Option<Vec<String>>>> = std::rc::Rc::default();
        let listing = {
            let root = root.clone();
            cx.background_spawn(async move { project_files(&root) })
        };
        let loaded = files.clone();
        cx.spawn(async move |this, cx| {
            let list = listing.await;
            *loaded.borrow_mut() = Some(list);
            this.update(cx, |this, cx| this.search(cx)).ok();
        })
        .detach();
        Self {
            tabs,
            selected,
            field,
            include_non_project: false,
            root,
            files,
            results: Vec::new(),
            actions: Vec::new(),
            perform,
            selection: 0,
            open_file,
        }
    }

    fn query(&self, cx: &App) -> String {
        self.field.read(cx).text().trim().to_owned()
    }

    /// `GotoFileModel` with `DefaultChooseByNameItemProvider`: the files whose names match the
    /// pattern anywhere, ignoring case (`NameUtil.buildMatcher("*" + pattern)`), the best
    /// matching first, then by name and path.
    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.selection = 0;
        self.results.clear();
        // Only the files' tabs search files yet (`FileSearchEverywhereContributor`, in All too).
        let files_tab = matches!(self.tab_id(), "AllTab" | "FileSearchEverywhereContributor");
        if !query.is_empty()
            && files_tab
            && let Some(files) = self.files.borrow().as_ref()
        {
            let matcher = jolt_ui::name_matcher::build_matcher(&format!("*{query}"), jolt_ui::name_matcher::MatchingMode::IgnoreCase);
            self.results = files
                .iter()
                .filter_map(|path| {
                    let name = path.rsplit('/').next().unwrap_or(path);
                    let fragments = matcher.matching_fragments(name)?;
                    Some(FileMatch { path: path.clone(), name: name.to_owned(), degree: matcher.matching_degree(name), fragments })
                })
                .collect();
            self.results.sort_by(|a, b| b.degree.cmp(&a.degree).then_with(|| a.name.cmp(&b.name)).then_with(|| a.path.cmp(&b.path)));
        }
        // `ActionSearchEverywhereContributor` (in All too): the actions whose texts match, the
        // enabled ones first (`GotoActionModel.MatchedValue.compareTo`), then by how well.
        self.actions.clear();
        if !query.is_empty() && matches!(self.tab_id(), "AllTab" | "ActionSearchEverywhereContributor") {
            let matcher = jolt_ui::name_matcher::build_matcher(&format!("*{query}"), jolt_ui::name_matcher::MatchingMode::IgnoreCase);
            self.actions = menu_actions(cx)
                .into_iter()
                .filter_map(|(id, text, location, shortcut)| {
                    let fragments = matcher.matching_fragments(&text)?;
                    let enabled = jolt_ui::popup_menu::ActionAvailability::enabled(&id, &text, cx);
                    Some(ActionMatch { degree: matcher.matching_degree(&text), id, text, location, shortcut, enabled, fragments })
                })
                .collect();
            self.actions.sort_by(|a, b| b.enabled.cmp(&a.enabled).then_with(|| b.degree.cmp(&a.degree)).then_with(|| a.text.cmp(&b.text)));
        }
        cx.notify();
    }

    /// The popup is expanded while there is a pattern (`isCompactViewMode`).
    fn expanded(&self, cx: &App) -> bool {
        !self.query(cx).is_empty()
    }

    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(action) = self.selection.checked_sub(self.results.len()).and_then(|i| self.actions.get(i)) {
            // `GotoActionAction.openOptionOrPerformAction`: a disabled action does nothing.
            if action.enabled {
                let id = action.id.clone();
                window.remove_window();
                (self.perform)(id, cx);
            }
            return;
        }
        let Some(result) = self.results.get(self.selection) else { return };
        let path = self.root.join(&result.path);
        (self.open_file)(path, cx);
        window.remove_window();
    }

    /// The next or previous tab, round (`SeTabSwitchAction`), searching it again.
    fn switch_tab(&mut self, next: bool, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        self.selected = if next { (self.selected + 1) % count } else { (self.selected + count - 1) % count };
        self.search(cx);
    }

    fn move_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.results.len() + self.actions.len();
        if count == 0 {
            return;
        }
        self.selection = if down { (self.selection + 1) % count } else { (self.selection + count - 1) % count };
        cx.notify();
    }

    /// `HeaderTabbedPaneUI`: a tab's label width (the text in its border) and the tab's width,
    /// the label at least the content's least width (`IslandsUICustomization.calculateTabWidth`).
    fn tab_widths(&self, window: &Window, cx: &App) -> Vec<(f32, f32)> {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let min_content = theme.int("TabbedPane.tabContentMinWidth", 24) as f32;
        self.tabs
            .iter()
            .map(|tab| {
                let label = f32::from(java_string_width(&tab.name, &font, theme.ui_font_size, window)) + 2. * TAB_LABEL_BORDER;
                (label, label.max(min_content) + 2. * TAB_INSET)
            })
            .collect()
    }

    fn tab_id(&self) -> &'static str {
        self.tabs[self.selected].id
    }

    /// The tabs of targets (files, classes, symbols) filter by scope.
    fn has_scope_chooser(&self) -> bool {
        matches!(
            self.tab_id(),
            "FileSearchEverywhereContributor" | "ClassSearchEverywhereContributor" | "SymbolSearchEverywhereContributor"
        )
    }

    /// The header's height (`SePopupHeaderPane`): the tabs' height in the header's insets
    /// (`SearchEverywhere.Header.insets`) and the line under it.
    fn header_height(cx: &App) -> f32 {
        let theme = cx.theme();
        let insets = theme.insets("SearchEverywhere.Header.insets", jolt_ui::Insets::new(2, 4, 0, 9));
        f32::from(insets.top) + theme.int("TabbedPane.tabHeight", 40) as f32 + f32::from(insets.bottom) + 1.
    }

    /// The search row's height: the field in `SearchFieldWithExtension`'s border and the wrapper's.
    fn field_row_height() -> f32 {
        FIELD_HEIGHT + 2. * (jolt_ui::search_field::CONTENT_INSET + jolt_ui::search_field::BORDER_INSET) + 2. * FIELD_WRAPPER_Y
    }

    /// `calcPreferredSize` in the compact mode: at least the least width, as tall as the header,
    /// the search field and the collapsed splitter's line.
    pub fn compact_size(cx: &App) -> gpui::Size<f32> {
        gpui::size(MIN_WIDTH, Self::header_height(cx) + Self::field_row_height() + 1.)
    }

    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let insets = theme.insets("SearchEverywhere.Header.insets", jolt_ui::Insets::new(2, 4, 0, 9));
        let tab_height = theme.int("TabbedPane.tabHeight", 40) as f32;
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let label_height = metrics.height as f32 + 2. * TAB_LABEL_BORDER;
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let mut x = f32::from(insets.left);
        let mut tabs = Vec::new();
        for (index, (tab, (label, width))) in self.tabs.iter().zip(self.tab_widths(window, cx)).enumerate() {
            let selected = index == self.selected;
            let group = SharedString::from(format!("se-tab-{index}"));
            // The label centered in the tab, its halves whole, shifted a pixel down.
            let label_x = ((width - label) / 2.).floor();
            let label_y = ((tab_height - label_height) / 2.).floor() + TAB_LABEL_SHIFT_Y;
            tabs.push(
                div()
                    .id(("se-tab", index))
                    .group(group.clone())
                    .absolute()
                    .left(px(x))
                    .top(insets.top)
                    .w(px(width))
                    .h(px(tab_height))
                    // `IslandsTabPainter`: the pill under the tab.
                    .child(jolt_ui::islands_tab::pill(px(tab_height), false, true, selected, group, theme))
                    .child(
                        div()
                            .absolute()
                            .left(px(label_x + TAB_LABEL_BORDER))
                            .top(px(label_y + TAB_LABEL_BORDER) + metrics.top_for_baseline(metrics.ascent))
                            .line_height(metrics.line_height())
                            .whitespace_nowrap()
                            .text_color(foreground)
                            .child(tab.name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = index;
                        cx.notify();
                    })),
            );
            x += width;
        }
        // The filter toolbar (`BigPopup.headerToolbarInsets`): the scope check box, then Preview,
        // the filter and Show in Find Tool Window, against the header's right inset.
        let toolbar = theme.insets("SearchEverywhere.Header.toolbarInsets", jolt_ui::Insets::new(2, 18, 2, 9));
        let checkbox_label = "Include non-project items";
        // The tab's filter (`getHeaderActions`): the target tabs' scope chooser
        // (`SeScopeChooserActionProvider`, "Project Files"), else the All tab's scope check box.
        let scope = self.has_scope_chooser();
        let scope_text = "Project Files";
        let checkbox_width = if scope {
            jolt_ui::ActionButtonWithText::width(scope_text, window, cx)
        } else {
            CheckBox::width(checkbox_label, window, cx) + CHECKBOX_RIGHT
        };
        let button = jolt_ui::action_toolbar::BUTTON_WIDTH;
        let button_height = jolt_ui::action_toolbar::BUTTON_HEIGHT;
        let toolbar_width = f32::from(toolbar.left) + checkbox_width + 3. * button + f32::from(toolbar.right);
        let toolbar_height = f32::from(toolbar.top) + button_height + f32::from(toolbar.bottom);
        let toolbar_x = MIN_WIDTH - f32::from(insets.right) - toolbar_width;
        let toolbar_y = f32::from(insets.top) + ((tab_height - toolbar_height) / 2.).floor();
        let this = cx.weak_entity();
        let header_height = Self::header_height(cx);
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(header_height))
            .bg(theme.color_chain(&["ComplexPopup.Header.background", "Popup.background"], 0x2B2D30))
            .border_b_1()
            // `CustomFrameDecorations.separatorForeground`: `JBUI.CurrentTheme.Separator.color`.
            .border_color(theme.color_or("Separator.separatorColor", 0x393B40))
            .children(tabs)
            .child(
                div()
                    .absolute()
                    .left(px(toolbar_x + f32::from(toolbar.left)))
                    .top(px(toolbar_y + f32::from(toolbar.top)))
                    .flex()
                    .h(px(button_height))
                    .when(scope, |toolbar| {
                        toolbar.child(jolt_ui::unported::wrap(jolt_ui::ActionButtonWithText::new("se-scope", scope_text).mnemonic(0), true))
                    })
                    // The check box laid out in the button height from its top (its icon as tall).
                    .when(!scope, |toolbar| {
                        toolbar.child(div().w(px(checkbox_width)).h(px(button_height)).child(
                            // The search doesn't read it yet.
                            CheckBox::new("se-everywhere", checkbox_label, self.include_non_project).unported().on_toggle(
                                move |checked, _, cx| {
                                    this.update(cx, |this, cx| {
                                        this.include_non_project = checked;
                                        cx.notify();
                                    })
                                    .ok();
                                },
                            ),
                        ))
                    })
                    // `PreviewAction`, `SearchEverywhereFiltersAction` (`ShowFilterAction`) and
                    // `ShowInFindToolWindowAction`.
                    .child(
                        ActionButton::new("se-preview", "expui/general/previewHorizontally.svg")
                            .help(jolt_ui::help_tooltip::HelpTooltip::new(ide_message("search.everywhere.preview.action.text", cx)))
                            .unported(),
                    )
                    .child(
                        ActionButton::new("se-filter", "expui/general/filter.svg")
                            .help(jolt_ui::help_tooltip::HelpTooltip::new(ide_message("action.ToggleAction.show.filter.text.filter", cx)))
                            .unported(),
                    )
                    .child(
                        ActionButton::new("se-find", "expui/general/openInToolWindow.svg")
                            .help(jolt_ui::help_tooltip::HelpTooltip::new(ide_message("show.in.find.window.button.name", cx)))
                            .unported(),
                    ),
            )
    }

    fn render_field(&self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let background = theme.color_or("Popup.background", 0x2B2D30);
        // `HintHelper`: "Type / to see commands" as a text icon after the text, in
        // `BigPopup.searchFieldGrayForeground`, 3 in from its top and left.
        let hint = jolt_ui::text_icon::TextIcon::new(
            "Type / to see commands",
            theme.ui_font_size,
            theme.color_or("SearchEverywhere.SearchField.infoForeground", 0x868A91),
            gpui::transparent_black(),
        )
        .insets_sides(HINT_INSET, HINT_INSET, 0., 0.);
        let hint_size = hint.icon_size(window, cx);
        // `addHistoryExtensionToTextField`: the search icon with its history arrow before the text;
        // the hint, added last, is laid out first, at the right end. Only a tab with commands
        // shows it (`isCommandsSupported`, the All tab).
        let mut extensions = vec![Extension::search(true)];
        if self.tab_id() == "AllTab" {
            extensions.insert(0, Extension::text(hint, hint_size));
        }
        div().flex_none().w_full().h(px(Self::field_row_height())).px(px(FIELD_WRAPPER_X)).py(px(FIELD_WRAPPER_Y)).bg(background).child(
            SearchFieldWithExtension::new("")
                .editor(self.field.clone())
                .background(background)
                .field_height(FIELD_HEIGHT)
                .extensions(extensions),
        )
    }
}

/// `SeResultJBList`'s insets above and below the rows.
const LIST_INSET_Y: f32 = 4.;
/// `LcrRow`'s gap between its cells (`DEFAULT_GAP`).
const LCR_GAP: f32 = 6.;
/// The extended info row's insets (`JBUI.Borders.empty(8, 12)`).
const INFO_INSET_Y: f32 = 8.;
const INFO_INSET_X: f32 = 12.;

impl SearchEverywhere {
    /// The extended info row's height: its insets around a label row.
    fn info_height(cx: &App) -> f32 {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        2. * INFO_INSET_Y + metrics.height as f32
    }

    /// `SeTargetItemPresentationRenderer` for a file: its icon, its name (the matched ranges
    /// highlighted while selected), its folder in grey, and the project at the right with its
    /// icon; in a popup row (`configListRendererFixedHeight`).
    fn render_row(&self, index: usize, result: &FileMatch, width: f32, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme();
        let selected = index == self.selection;
        let row_height = f32::from(jolt_ui::current_theme::list::row_height(theme));
        let inset = f32::from(theme.px("Popup.Selection.leftRightInset", 8));
        let inner = theme.insets("Popup.Selection.innerInsets", jolt_ui::Insets::new(0, 8, 0, 8));
        let left = inset + f32::from(inner.left);
        let right = inset + f32::from(inner.right);
        let foreground =
            if selected { theme.color_or("List.selectionForeground", 0xD1D3D9) } else { theme.color_or("List.foreground", 0xD1D3D9) };
        let gray = theme.color_or("Component.infoForeground", 0x868A91);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        let text_x = left + jolt_ui::colored_text::ICON_SIZE + LCR_GAP;
        // The name, with the matched ranges as search matches while the row is selected.
        let mut fragments = Vec::new();
        let mut at = 0;
        for range in result.fragments.iter().filter(|_| selected) {
            if range.start > at {
                fragments.push(jolt_ui::colored_text::Fragment::new(result.name[at..range.start].to_owned(), foreground));
            }
            fragments.push(jolt_ui::colored_text::Fragment::new(result.name[range.clone()].to_owned(), foreground).search_match(true));
            at = range.end;
        }
        if at < result.name.len() {
            fragments.push(jolt_ui::colored_text::Fragment::new(result.name[at..].to_owned(), foreground));
        }
        let name_width = f32::from(java_string_width(&result.name, &font, size, window));
        let container = match result.path.rfind('/') {
            Some(slash) => result.path[..slash].to_owned(),
            None => ".".to_owned(),
        };
        let location = self.root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let location_width = f32::from(java_string_width(&location, &font, size, window));
        let location_icon_x = width - right - jolt_ui::colored_text::ICON_SIZE;
        let location_x = location_icon_x - LCR_GAP - location_width;
        let baseline = metrics.label_baseline(0, row_height as i32);
        let text = |content: String, x: f32, color: gpui::Hsla| {
            div()
                .absolute()
                .left(px(x))
                .top(metrics.top_for_baseline(baseline))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(color)
                .child(content)
        };
        let icon_y = ((row_height - jolt_ui::colored_text::ICON_SIZE) / 2.).floor();
        let cell_height = metrics.height as f32 + 2. * jolt_ui::colored_text::TEXT_BORDER;
        let cell_top = ((row_height - cell_height + 1.) / 2.).floor();
        div()
            .id(("se-row", index))
            .relative()
            .w(px(width))
            .h(px(row_height))
            .when(selected, |row| {
                row.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(inset))
                        .right(px(inset))
                        .rounded(px(theme.int("Popup.Selection.arc", 8) as f32 / 2.))
                        .bg(theme.color_or("List.selectionBackground", 0x2E436E)),
                )
            })
            .child(div().absolute().left(px(left)).top(px(icon_y)).child(jolt_ui::icon(crate::project_view::file_icon(&result.name))))
            // `LcrTextImpl`: a colored component without ipad (its text border around the font's
            // height), centered in the row rounding down the room above; it paints the matches.
            .child(
                div().absolute().top(px(cell_top)).left_0().w(px(text_x + name_width + 2.)).h(px(cell_height)).child(
                    jolt_ui::colored_text::ColoredCell::new(cell_height)
                        .ipad(text_x - jolt_ui::colored_text::TEXT_BORDER, 0.)
                        .append_all(fragments),
                ),
            )
            .child(text(container, text_x + name_width + LCR_GAP, if selected { foreground } else { gray }))
            .child(text(location, location_x, if selected { foreground } else { gray }))
            .child(div().absolute().left(px(location_icon_x)).top(px(icon_y)).child(jolt_ui::icon("expui/nodes/module.svg")))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.selection != index {
                    this.selection = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selection = index;
                this.open_selected(window, cx);
            }))
            .into_any_element()
    }

    /// An action's row (`GotoActionModel.GotoActionListCellRenderer`): its icon place, its text
    /// with the matches while selected, greyed while disabled, its menu path after it, and its
    /// shortcut at the right.
    fn render_action_row(
        &self,
        index: usize,
        action: &ActionMatch,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme();
        let selected = index == self.selection;
        let row_height = f32::from(jolt_ui::current_theme::list::row_height(theme));
        let inset = f32::from(theme.px("Popup.Selection.leftRightInset", 8));
        let inner = theme.insets("Popup.Selection.innerInsets", jolt_ui::Insets::new(0, 8, 0, 8));
        let left = inset + f32::from(inner.left);
        let right = inset + f32::from(inner.right);
        let foreground = if !action.enabled {
            theme.color_or("Label.disabledForeground", 0x6F737A)
        } else if selected {
            theme.color_or("List.selectionForeground", 0xD1D3D9)
        } else {
            theme.color_or("List.foreground", 0xD1D3D9)
        };
        let gray = theme.color_or("Component.infoForeground", 0x868A91);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        let text_x = left + jolt_ui::colored_text::ICON_SIZE + LCR_GAP;
        let mut fragments = Vec::new();
        let mut at = 0;
        for range in action.fragments.iter().filter(|_| selected) {
            if range.start > at {
                fragments.push(jolt_ui::colored_text::Fragment::new(action.text[at..range.start].to_owned(), foreground));
            }
            fragments.push(jolt_ui::colored_text::Fragment::new(action.text[range.clone()].to_owned(), foreground).search_match(true));
            at = range.end;
        }
        if at < action.text.len() {
            fragments.push(jolt_ui::colored_text::Fragment::new(action.text[at..].to_owned(), foreground));
        }
        let name_width = f32::from(java_string_width(&action.text, &font, size, window));
        let shortcut = action.shortcut.clone().unwrap_or_default();
        let shortcut_width = f32::from(java_string_width(&shortcut, &font, size, window));
        let baseline = metrics.label_baseline(0, row_height as i32);
        let text = |content: String, x: f32, color: gpui::Hsla| {
            div()
                .absolute()
                .left(px(x))
                .top(metrics.top_for_baseline(baseline))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(color)
                .child(content)
        };
        let cell_height = metrics.height as f32 + 2. * jolt_ui::colored_text::TEXT_BORDER;
        let cell_top = ((row_height - cell_height + 1.) / 2.).floor();
        div()
            .id(("se-action-row", index))
            .relative()
            .w(px(width))
            .h(px(row_height))
            .when(selected, |row| {
                row.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(inset))
                        .right(px(inset))
                        .rounded(px(theme.int("Popup.Selection.arc", 8) as f32 / 2.))
                        .bg(theme.color_or("List.selectionBackground", 0x2E436E)),
                )
            })
            .child(
                div().absolute().top(px(cell_top)).left_0().w(px(text_x + name_width + 2.)).h(px(cell_height)).child(
                    jolt_ui::colored_text::ColoredCell::new(cell_height)
                        .ipad(text_x - jolt_ui::colored_text::TEXT_BORDER, 0.)
                        .append_all(fragments),
                ),
            )
            .child(text(action.location.clone(), text_x + name_width + LCR_GAP, if selected { foreground } else { gray }))
            .child(text(shortcut.to_string(), width - right - shortcut_width, if selected { foreground } else { gray }))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.selection != index {
                    this.selection = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selection = index;
                this.open_selected(window, cx);
            }))
            .into_any_element()
    }

    /// The results under the field, then the selected file's path (`extendedInfoContainer`).
    fn render_results(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // The rows take the list's width, less the vertical scroll bar's while the rows overflow.
        let theme = cx.theme();
        let row_height = f32::from(jolt_ui::current_theme::list::row_height(theme));
        let list_height = f32::from(jolt_ui::current_theme::big_popup_max_list_height())
            - Self::header_height(cx)
            - Self::field_row_height()
            - Self::info_height(cx);
        let overflows = (self.results.len() + self.actions.len()) as f32 * row_height + 2. * LIST_INSET_Y > list_height;
        let width = if overflows { MIN_WIDTH - f32::from(jolt_ui::scrollbar::THICKNESS) } else { MIN_WIDTH };
        let files = self.results.len();
        let mut rows: Vec<gpui::AnyElement> =
            self.results.iter().enumerate().map(|(index, result)| self.render_row(index, result, width, window, cx)).collect();
        rows.extend(self.actions.iter().enumerate().map(|(i, action)| self.render_action_row(files + i, action, width, window, cx)));
        let theme = cx.theme();
        let medium = theme.ui_font_size - px(1.);
        let medium_metrics = FontMetrics::new(&theme.ui_font_family, medium, FontWeight::NORMAL, cx);
        let label_height = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx).height;
        let info = self.results.get(self.selection).map(|result| self.root.join(&result.path).display().to_string()).unwrap_or_default();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme.color_or("Popup.background", 0x2B2D30))
            .child(div().id("se-results").flex_1().min_h_0().overflow_y_scroll().pt(px(LIST_INSET_Y)).pb(px(LIST_INSET_Y)).children(rows))
            .child(
                div().relative().flex_none().h(px(Self::info_height(cx))).child(
                    div()
                        .absolute()
                        .left(px(INFO_INSET_X))
                        .top(px(INFO_INSET_Y) + medium_metrics.top_for_baseline(medium_metrics.label_baseline(0, label_height)))
                        .line_height(medium_metrics.line_height())
                        .text_size(medium)
                        .whitespace_nowrap()
                        .text_color(theme.color_or("Component.infoForeground", 0x868A91))
                        .child(info),
                ),
            )
    }
}

/// The project's files from `root`: what git tracks and what it doesn't ignore, or, outside a
/// repository, every file under the root but hidden folders.
pub(crate) fn project_files(root: &std::path::Path) -> Vec<String> {
    let output = std::process::Command::new(jolt_git::executable())
        .args(["-c", "core.quotepath=false", "ls-files", "--cached", "--others", "--exclude-standard"])
        .current_dir(root)
        .output();
    if let Ok(output) = output
        && output.status.success()
    {
        return String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned).collect();
    }
    folder_files(root)
}

/// The files under `root` that git tracks.
pub(crate) fn tracked_files(root: &std::path::Path) -> Vec<String> {
    let output =
        std::process::Command::new(jolt_git::executable()).args(["-c", "core.quotepath=false", "ls-files"]).current_dir(root).output();
    match output {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned).collect(),
        _ => Vec::new(),
    }
}

/// Every file under `root` but those in hidden folders.
pub(crate) fn folder_files(root: &std::path::Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push(path);
            } else if let Ok(relative) = path.strip_prefix(root) {
                files.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    files
}

impl Render for SearchEverywhere {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.render_header(window, cx);
        let field = self.render_field(window, cx);
        // `updateViewMode`: the results show with a pattern, the popup as tall as the list's most
        // (`BigPopup.maxListHeight`); without one it shrinks back to the header and the field.
        let expanded = self.expanded(cx);
        let height = if expanded { f32::from(jolt_ui::current_theme::big_popup_max_list_height()) } else { Self::compact_size(cx).height };
        if (f32::from(window.bounds().size.height) - height).abs() > 0.5 {
            window.resize(gpui::size(px(MIN_WIDTH), px(height)));
        }
        let results = expanded.then(|| self.render_results(window, cx));
        let theme = cx.theme();
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.switch_tab(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.switch_tab(false, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_selection(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.move_selection(false, cx)))
            .on_action(cx.listener(|this, _: &OpenSelected, window, cx| this.open_selected(window, cx)))
            .on_action(|_: &Close, window, _| window.remove_window())
            .bg(theme.color_or("Popup.background", 0x2B2D30))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .child(header)
            .child(field)
            .when_some(results, |popup, results| popup.child(results))
    }
}

/// Shows Search Everywhere on `tab` over `window` (`SeFrontendService.calcPositionAndShow`):
/// centered across the window, its middle a quarter of the way down.
pub(crate) fn show(tab: &str, root: std::path::PathBuf, open_file: OpenFile, perform: PerformAction, window: &mut Window, cx: &mut App) {
    let content = cx.new(|cx| SearchEverywhere::new(tab, root, open_file, perform, cx));
    let size = SearchEverywhere::compact_size(cx);
    let frame = window.bounds();
    let (frame_width, frame_height) = (f32::from(frame.size.width) as i32, f32::from(frame.size.height) as i32);
    let x = (frame_width - size.width as i32) / 2;
    let y = frame_height / 4 - size.height as i32 / 2;
    let origin = frame.origin + gpui::point(px(x as f32), px(y as f32));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::new(origin, gpui::size(px(size.width), px(size.height))))),
        titlebar: None,
        focus: true,
        kind: gpui::WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let root = content.clone();
    cx.open_window(options, move |window, cx| {
        // A heavyweight popup (`AbstractPopup.show`), showing the default border.
        let border = jolt_ui::popup_window::default_border(cx);
        jolt_ui::popup_window::configure(window, jolt_ui::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
        root.update(cx, |_, cx| {
            // `cancelOnClickOutside`: the popup closes when another window takes the focus.
            cx.observe_window_activation(window, |_, window, _| {
                if !window.is_window_active() {
                    window.remove_window();
                }
            })
            .detach();
        });
        let focus = root.focus_handle(cx);
        window.focus(&focus, cx);
        root
    })
    .detach();
}

/// A message of IdeBundle.
fn ide_message(key: &str, cx: &App) -> String {
    jolt_ui::popup_menu::ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_default().to_string()
}
