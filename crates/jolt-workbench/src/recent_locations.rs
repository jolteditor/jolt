// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/RecentLocationsAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/RecentLocationsDataModel.kt
// - platform/platform-impl/src/com/intellij/ide/actions/RecentLocationsRenderer.java
// - platform/platform-api/src/com/intellij/ui/speedSearch/ListWithFilter.java
// - platform/platform-api/src/com/intellij/ui/speedSearch/NameFilteringListModel.java

//! Recent Locations: the places the caret was at, or only those edited, each with the lines around it.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    InteractiveElement as _, IntoElement, Keystroke, MouseButton, ParentElement as _, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, canvas, div, point, px, size,
};
use jolt_editor::{Document, Editor, Excerpt, Opened, SnippetLook};
use jolt_lsp::FileSymbol;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::field_extensions::Extension;
use jolt_ui::form::BorderedField;
use jolt_ui::list_selection::{self, KeyMove, ListSelection, Viewport};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts};
use jolt_ui::popup_window::{self, PopupCornerType};
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::speed_search::{Comparator, SpeedSearch, SpeedSearchHost, SpeedSearchInput};
use jolt_ui::text_field::TextField;
use jolt_ui::text_metrics::FontMetrics;
use jolt_ui::window_mouse::{WindowMouse, resize_zones};
use jolt_ui::{ActiveTheme as _, Theme};

use crate::editor_area::EditorArea;
use crate::language_servers::LanguageServers;
use crate::place_history::Place;

pub(crate) const KEY_CONTEXT: &str = "RecentLocations";
/// `LOCATION_SETTINGS_KEY`.
const DIMENSION_KEY: &str = "recent.locations.popup";
/// `getDefaultWidth` and `getDefaultHeight`, `getMinimumWidth` and `getMinimumHeight`.
const DEFAULT_SIZE: gpui::Size<f32> = size(700., 530.);
const MINIMUM_SIZE: gpui::Size<f32> = size(600., 450.);
/// `createHeaderPanel`: the header's height and its border.
const HEADER_HEIGHT: f32 = 29.;
const HEADER_INSETS: (f32, f32) = (5., 8.);
/// `JBList`'s border above the first row and below the last.
const LIST_INSET: f32 = 4.;
/// `recent.locations.lines.before.and.after`.
const LINES_AROUND: usize = 2;
/// `getTrimmedRange`: the characters shown of a line.
const LINE_LIMIT: usize = 1000;
/// The title's border above and below, and its gap after the icon.
const TITLE_INSETS: (f32, f32) = (8., 5.);
const TITLE_ICON_GAP: f32 = 6.;
/// The gaps beside the title and the time (`createNorthPanel`).
const NORTH_GAP: f32 = 8.;
/// The line above each row but the first.
const SEPARATOR: f32 = 1.;
/// The editor's border: at the left, and below the lines.
const EDITOR_INSETS: (f32, f32) = (4., 6.);

pub(crate) enum RecentLocationsEvent {
    /// Go to these places, one after another.
    Go(Vec<Place>),
    Closed,
}

/// A place's row (`RecentLocationItem`).
struct Item {
    place: Place,
    name: SharedString,
    icon: &'static str,
    /// What the place is in, from the outermost on.
    breadcrumbs: Option<String>,
    /// The lines around the place, or that there is nothing in them.
    text: String,
    is_empty: bool,
    lines: Range<usize>,
    editor: Entity<Editor>,
    document: Arc<Document>,
}

/// The lines around `line` to show, without the blank ones at the ends (`getTrimmedRange`).
fn lines_around(document: &Document, line: usize) -> RangeInclusive<usize> {
    let count = document.line_count();
    let line = line.min(count - 1);
    let (before, after) = (LINES_AROUND.min(line), LINES_AROUND.min(count - line));
    let first = line.saturating_sub(before + LINES_AROUND - after);
    let last = (line + after + LINES_AROUND - before).min(count - 1);
    let is_blank = |line: &usize| document.line(*line).trim().is_empty();
    let Some(start) = (first..=last).find(|line| !is_blank(line)) else { return first..=first };
    start..=(start..=last).rev().find(|line| !is_blank(line)).unwrap_or(start)
}

/// The symbols that hold `offset`, from the outermost on (`FileBreadcrumbsCollector.computeCrumbs`).
fn breadcrumbs(symbols: &[FileSymbol], offset: usize) -> Vec<&str> {
    let mut found = Vec::new();
    let mut symbols = symbols;
    while let Some(symbol) = symbols.iter().find(|symbol| symbol.range.contains(&offset)) {
        found.push(symbol.name.as_str());
        symbols = &symbol.children;
    }
    found
}

/// The row to select for `pattern`, as `NameFilteringListModel.getClosestMatchIndex` says: the one
/// whose text it is, or else the first that starts with it.
fn closest_match<'a>(texts: impl Iterator<Item = &'a str> + Clone, pattern: &str) -> Option<usize> {
    let pattern = pattern.to_uppercase();
    let texts = texts.map(str::to_uppercase);
    texts.clone().position(|text| text == pattern).or_else(|| texts.clone().position(|text| text.starts_with(&pattern)))
}

fn message(key: &str, cx: &App) -> SharedString {
    ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_default()
}

pub(crate) struct RecentLocations {
    root: PathBuf,
    area: WeakEntity<EditorArea>,
    servers: WeakEntity<LanguageServers>,
    only_edited: bool,
    items: Vec<Item>,
    /// The items that match the text typed, by their index.
    shown: Vec<usize>,
    /// The items there were when the header was last told (`titleUpdater`).
    count: usize,
    selection: ListSelection,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
    /// Whether a press on a row goes on, which selects the rows it is dragged over.
    pressed: bool,
    search: SpeedSearch,
    pattern: Option<String>,
    field: Entity<TextField>,
    origin: Rc<Cell<gpui::Point<Pixels>>>,
    focus: FocusHandle,
    frame: AnyWindowHandle,
    window: Option<AnyWindowHandle>,
    mouse: Entity<WindowMouse>,
    closed: bool,
    /// The colors and breadcrumbs being found out.
    finding: Vec<gpui::Task<()>>,
    _keys: gpui::Subscription,
}

impl EventEmitter<RecentLocationsEvent> for RecentLocations {}

/// `RecentLocationsAction.showPopup`.
pub(crate) fn show(
    root: PathBuf,
    area: WeakEntity<EditorArea>,
    servers: WeakEntity<LanguageServers>,
    only_edited: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<RecentLocations> {
    let frame = window.window_handle();
    let popup = cx.new(|cx| RecentLocations::new(root.clone(), area, servers, only_edited, frame, cx));
    let stored = jolt_settings::window_state::restore(&root, DIMENSION_KEY, window, cx);
    let (display, bounds) = match stored {
        Some((display, bounds)) => (Some(display), bounds),
        None => {
            let origin = popup_window::centered(window.bounds(), DEFAULT_SIZE, cx);
            (window.display(cx).map(|display| display.id()), Bounds::new(origin, DEFAULT_SIZE.map(px)))
        }
    };
    let options = popup_window::resizable_options(bounds, display, MINIMUM_SIZE);
    let theme = cx.theme();
    let border = if cfg!(target_os = "macos") && theme.is_dark() { header_background(theme) } else { popup_window::default_border(cx) };
    let owned = popup_window::Owned::by(window);
    let content = popup.clone();
    cx.open_window(options, move |window, cx| {
        popup_window::configure(window, PopupCornerType::RoundedWindow, Some(border), cx);
        content.update(cx, |this, cx| {
            let own = window.window_handle();
            this.window = Some(own);
            this.load(window, cx);
            let field = this.field.focus_handle(cx);
            // The field can't have the focus (`setFocusable(false)`).
            cx.on_focus(&field, window, |this, window, cx| window.focus(&this.focus, cx)).detach();
            cx.observe_window_activation(window, move |_, window, cx| {
                cx.notify();
                if window.is_window_active() {
                    return;
                }
                let _own = &owned;
                // Which window is active is known once that settles.
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    this.update_in(cx, |this, _, cx| {
                        if cx.active_window() != Some(own) {
                            this.close(cx);
                        }
                    })
                    .ok();
                })
                .detach();
            })
            .detach();
        });
        let focus = content.focus_handle(cx);
        window.focus(&focus, cx);
        content
    })
    .detach();
    popup
}

/// `JBUI.CurrentTheme.Popup.headerBackground(false)`, which `CaptionPanel` fills.
fn header_background(theme: &Theme) -> Hsla {
    theme.color_or("Popup.Header.inactiveBackground", 0xEDEDED)
}

impl RecentLocations {
    fn new(
        root: PathBuf,
        area: WeakEntity<EditorArea>,
        servers: WeakEntity<LanguageServers>,
        only_edited: bool,
        frame: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        // The shortcuts registered on the list come before the keymap's actions.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            this.update(cx, |this, cx| {
                let is_here = this.window == Some(window.window_handle()) && this.focus.is_focused(window);
                if is_here && this.key(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        let scroll = ScrollHandle::new();
        let scrollbar = scrollbar::for_handle(&scroll, cx);
        Self {
            root,
            area,
            servers,
            only_edited,
            items: Vec::new(),
            shown: Vec::new(),
            count: 0,
            selection: ListSelection::new(),
            scroll,
            scrollbar,
            pressed: false,
            search: SpeedSearch::new(Comparator::LIST_FILTER),
            pattern: None,
            field: cx.new(TextField::new),
            origin: Rc::default(),
            focus: cx.focus_handle(),
            frame,
            window: None,
            mouse: cx.new(|_| WindowMouse::default()),
            closed: false,
            finding: Vec::new(),
            _keys: keys,
        }
    }

    /// `updateModel`: takes the places anew, with nothing typed and the first one selected.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(area) = self.area.upgrade() else { return };
        let mut read: HashMap<PathBuf, Option<Arc<Document>>> = HashMap::new();
        let mut document = |path: &Path, cx: &App| {
            if let Some(editor) = area.read(cx).cached_editor(path) {
                return Some(editor.read(cx).document().clone());
            }
            let read = read.entry(path.to_path_buf()).or_insert_with(|| match jolt_editor::document::open(path) {
                Opened::Text(document) => Some(document),
                _ => None,
            });
            read.clone()
        };
        let mut items = Vec::new();
        for place in area.read(cx).recent_places(self.only_edited) {
            let Some(document) = document(&place.path, cx) else { continue };
            let lines = lines_around(&document, place.line);
            let lines = *lines.start()..lines.end() + 1;
            let cut = |line| document.line_slice(line, 0, LINE_LIMIT);
            let text = lines.clone().map(cut).collect::<Vec<_>>().join("\n");
            let is_empty = text.is_empty();
            let text = if is_empty { message("recent.locations.popup.empty.file.text", cx).to_string() } else { text };
            let excerpt = Excerpt { first_line: Some(lines.start), largest_number: lines.end };
            let shown = Arc::new(Document::from_text(&text));
            let editor = cx.new(|cx| excerpt.snippet(shown, window, cx));
            items.push(Item {
                name: place.path.file_name().unwrap_or(place.path.as_os_str()).to_string_lossy().into_owned().into(),
                icon: crate::project_view::file_icon_for(&place.path),
                breadcrumbs: None,
                text,
                is_empty,
                lines,
                editor,
                document,
                place,
            });
        }
        self.items = items;
        self.count = self.items.len();
        self.shown = (0..self.count).collect();
        self.selection = if self.count > 0 { ListSelection::single(0) } else { ListSelection::new() };
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.finding.clear();
        self.find_colors(cx);
        self.find_breadcrumbs(cx);
        self.hide_search(cx);
        cx.notify();
    }

    /// `scheduleHighlightingIfNeeded`: colors the lines, once their files' syntax is known.
    fn find_colors(&mut self, cx: &mut Context<Self>) {
        let (parsed, unparsed): (Vec<_>, Vec<_>) = (0..self.items.len()).partition(|&index| !self.items[index].document.needs_parsing());
        for index in parsed {
            self.color(index, cx);
        }
        let documents: Vec<_> = unparsed.into_iter().map(|index| (index, self.items[index].document.clone())).collect();
        if documents.is_empty() {
            return;
        }
        self.finding.push(cx.spawn(async move |this, cx| {
            for (index, document) in documents {
                cx.background_spawn(async move { document.parse(None) }).await;
                this.update(cx, |this, cx| this.color(index, cx)).ok();
            }
        }));
    }

    /// `calcItemHighlights`: the colors that the file's editor gives the lines, if it has one, or their syntax.
    fn color(&mut self, index: usize, cx: &mut Context<Self>) {
        let item = &self.items[index];
        if item.is_empty {
            return;
        }
        let open = self.area.upgrade().and_then(|area| area.read(cx).cached_editor(&item.place.path));
        let open = open.filter(|editor| Arc::ptr_eq(editor.read(cx).document(), &item.document));
        let mut colors = Vec::new();
        let mut shown = 0;
        for line in item.lines.clone() {
            let start = item.document.char_index(line, 0);
            let length = item.document.line_len(line).min(LINE_LIMIT);
            let range = start..start + length;
            let spans = match &open {
                Some(editor) => editor.read(cx).colored(range.clone()),
                None => item.document.highlights(range.clone()),
            };
            colors.extend(spans.into_iter().filter_map(|mut span| {
                let (from, to) = (span.range.start.max(range.start), span.range.end.min(range.end));
                span.range = from.saturating_sub(start) + shown..to.saturating_sub(start) + shown;
                (from < to).then_some(span)
            }));
            shown += length + 1;
        }
        item.editor.update(cx, |editor, cx| editor.set_colors(colors, cx));
        cx.notify();
    }

    /// `collectBreadcrumbs`: a language server tells what each place is in.
    fn find_breadcrumbs(&mut self, cx: &mut Context<Self>) {
        let Some(servers) = self.servers.upgrade() else { return };
        let mut paths: Vec<_> = self.items.iter().map(|item| item.place.path.clone()).collect();
        paths.sort();
        paths.dedup();
        for path in paths {
            let client = servers.read(cx).clients_of(&path).find(|client| client.finds_file_symbols()).cloned();
            let Some(symbols) = client.and_then(|client| client.file_symbols(&path)) else { continue };
            self.finding.push(cx.spawn(async move |this, cx| {
                let Some(symbols) = symbols.await else { return };
                this.update(cx, |this, cx| {
                    for item in this.items.iter_mut().filter(|item| item.place.path == path) {
                        let line = item.place.line.min(item.document.line_count() - 1);
                        let offset = item.document.char_index(line, item.place.column.min(item.document.line_len(line)));
                        let found = breadcrumbs(&symbols, offset);
                        item.breadcrumbs = (!found.is_empty()).then(|| found.join(" > "));
                    }
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// `getSpeedSearchText`.
    fn item_text(&self, index: usize) -> String {
        let item = &self.items[index];
        let breadcrumbs = item.breadcrumbs.as_deref().unwrap_or(&item.name);
        format!("{breadcrumbs} {} {}", item.name, item.text)
    }

    /// `onSpeedSearchPatternChanged`, once the text typed has changed.
    fn follow_search(&mut self, cx: &mut Context<Self>) {
        let text = self.search.text().filter(|text| !text.is_empty()).map(str::to_owned);
        if text == self.pattern {
            return;
        }
        self.pattern = text;
        let pattern = self.pattern.clone().unwrap_or_default();
        self.field.update(cx, |field, cx| field.set_text(&pattern, cx));
        let before = self.selection.min().and_then(|row| self.shown.get(row)).copied();
        let matcher = self.pattern.as_ref().map(|pattern| self.search.matcher(pattern));
        let texts: Vec<_> = (0..self.items.len()).map(|index| self.item_text(index)).collect();
        self.shown = (0..self.items.len()).filter(|&index| matcher.as_ref().is_none_or(|matcher| matcher.matches(&texts[index]))).collect();
        let closest =
            self.pattern.as_ref().and_then(|pattern| closest_match(self.shown.iter().map(|&index| texts[index].as_str()), pattern));
        let kept = before.and_then(|before| self.shown.iter().position(|&index| index == before));
        self.selection = ListSelection::new();
        if !self.shown.is_empty() {
            self.select(closest.or(kept).unwrap_or(0), cx);
        }
    }

    /// `ScrollingUtil.selectItem`.
    fn select(&mut self, row: usize, cx: &mut Context<Self>) {
        self.change(cx, |selection, viewport| {
            viewport.ensure_index_visible(row as isize, 0);
            selection.set_interval(row, row);
        });
    }

    pub(crate) fn toggle_only_edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.only_edited = !self.only_edited;
        self.load(window, cx);
        window.focus(&self.focus, cx);
    }

    fn title_font_size(cx: &App) -> Pixels {
        let size = cx.theme().ui_font_size;
        // `FontUtil.minusOne`.
        if cfg!(windows) { size } else { size - px(1.) }
    }

    fn title_metrics(cx: &App) -> FontMetrics {
        FontMetrics::new(&cx.theme().ui_font_family, Self::title_font_size(cx), gpui::FontWeight::NORMAL, cx)
    }

    /// The title's height in its border.
    fn north_height(cx: &App) -> f32 {
        use jolt_ui::colored_text::{ICON_SIZE, IPAD_TOP, TEXT_BORDER};
        let text = (Self::title_metrics(cx).height as f32).max(ICON_SIZE) + 2. * TEXT_BORDER;
        2. * IPAD_TOP + text + TITLE_INSETS.0 + TITLE_INSETS.1
    }

    fn row_height(&self, row: usize, cx: &App) -> f32 {
        let separator = if row == 0 { 0. } else { SEPARATOR };
        let lines = self.items[self.shown[row]].lines.len() as f32 * Excerpt::line_height(cx);
        separator + Self::north_height(cx) + lines + EDITOR_INSETS.1
    }

    fn viewport(&self, cx: &App) -> Viewport {
        let ends = (0..self.shown.len()).scan(0., |end, row| {
            *end += self.row_height(row, cx);
            Some(*end)
        });
        Viewport {
            offset: -f32::from(self.scroll.offset().y),
            height: f32::from(self.scroll.bounds().size.height),
            row_height: 1.,
            rows: self.shown.len(),
            inset: LIST_INSET,
            ends: Some(ends.collect()),
        }
    }

    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ListSelection, &mut Viewport)) {
        let mut viewport = self.viewport(cx);
        change(&mut self.selection, &mut viewport);
        self.scroll.set_offset(point(px(0.), px(-viewport.offset)));
        cx.notify();
    }

    /// The shortcuts registered on the list. Returns whether `stroke` is one.
    fn key(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let plain = !stroke.modifiers.modified();
        match stroke.key.as_str() {
            // The first Escape takes what was typed away.
            "escape" if plain && self.search.is_active() => self.hide_search(cx),
            "escape" if plain => self.close(cx),
            "enter" if plain => self.go(cx),
            // Even while something is typed.
            "delete" | "backspace" if plain => self.remove_selected(window, cx),
            _ if ActionKeystrokes::matches("RecentLocations", stroke, cx) => self.toggle_only_edited(window, cx),
            _ => match KeyMove::of(stroke, true, cx) {
                Some(step) => self.change(cx, |selection, viewport| step.apply(selection, viewport)),
                None => return false,
            },
        }
        true
    }

    fn selected_places(&self) -> Vec<Place> {
        self.selection.rows().filter_map(|row| self.shown.get(row)).map(|&index| self.items[index].place.clone()).collect()
    }

    /// `navigateToSelected`: to each selected place, the first one last.
    fn go(&mut self, cx: &mut Context<Self>) {
        let mut places = self.selected_places();
        places.reverse();
        self.close(cx);
        cx.emit(RecentLocationsEvent::Go(places));
    }

    /// `removeItems`: takes the selected places out of the history.
    fn remove_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let places = self.selected_places();
        let Some(first) = self.selection.min().filter(|_| !places.is_empty()) else { return };
        let edited = self.only_edited;
        self.area.update(cx, |area, _| area.remove_places(edited, &places)).ok();
        self.load(window, cx);
        // Before the list is drawn again, for `hide_search` changes it.
        self.follow_search(cx);
        if !self.shown.is_empty() {
            self.select(if first < self.shown.len() { first } else { first.saturating_sub(1).min(self.shown.len() - 1) }, cx);
        }
    }

    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        cx.emit(RecentLocationsEvent::Closed);
        let (window, frame, root) = (self.window.take(), self.frame, self.root.clone());
        let Some(window) = window else { return };
        cx.defer(move |cx| {
            frame
                .update(cx, |_, frame, cx| {
                    window.update(cx, |_, window, cx| jolt_settings::window_state::store(&root, DIMENSION_KEY, window, frame, cx)).ok()
                })
                .ok();
            window.update(cx, |_, window, _| window.remove_window()).ok();
        });
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let key = if self.only_edited { "recent.locations.changed.locations" } else { "recent.locations.popup.title" };
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let grey = theme.color_chain(&["Component.infoForeground", "Label.infoForeground"], 0x868A91);
        let height = HEADER_HEIGHT - 2. * HEADER_INSETS.0;
        let title = ColoredCell::new(height)
            .append(Fragment::bold(message(key, cx), foreground))
            .append(Fragment::new(format!("  ({})", self.count), grey));
        let shortcut = ActionShortcuts::text("RecentLocations", cx).unwrap_or_default();
        // `UIUtil.getContextHelpForeground`.
        let help = theme.color_chain(&["Label.infoForeground", "Component.infoForeground"], 0x868A91);
        let this = cx.weak_entity();
        let check_box = CheckBox::new("recent-locations-edited", message("recent.locations.title.text", cx), self.only_edited)
            .note(format!(" {shortcut}"), help)
            .on_toggle(move |_, window, cx| _ = this.update(cx, |this, cx| this.toggle_only_edited(window, cx)));
        // Its border is empty, and its icon in the middle.
        let check_box_top = ((height - jolt_ui::checkbox::ICON_SIZE) / 2.).floor();
        div()
            .id("recent-locations-header")
            .relative()
            .flex_none()
            .h(px(HEADER_HEIGHT))
            .bg(header_background(theme))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(div().absolute().left(px(HEADER_INSETS.1)).top(px(HEADER_INSETS.0)).h(px(height)).right_0().child(title))
            .child(
                div()
                    .absolute()
                    .right(px(HEADER_INSETS.1))
                    .top(px(HEADER_INSETS.0 + check_box_top))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(check_box),
            )
            .into_any_element()
    }

    /// `ListWithFilter.mySearchField`, while something is typed.
    fn render_field(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.pattern.as_ref()?;
        let theme = cx.theme();
        let this = cx.weak_entity();
        // `noHits`: `LightColors.RED`.
        let no_hits = || theme.color_or("SearchField.errorBackground", 0x743A3A);
        let field = BorderedField::new(self.field.clone(), f32::from(window.viewport_size().width))
            .background(if self.shown.is_empty() { no_hits() } else { theme.color_or("TextField.background", 0x1E1F22) })
            .with_extension(Extension::search(false))
            .with_extension(Extension::clear(true, move |_, cx| _ = this.update(cx, |this, cx| this.hide_search(cx))));
        let background = theme.color_chain(&["Panel.background"], 0x2B2D30);
        Some(div().flex_none().w_full().bg(background).child(field).into_any_element())
    }

    fn render_row(&self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let item = &self.items[self.shown[row]];
        let selected = self.selection.contains(row);
        let separator = if row == 0 { 0. } else { SEPARATOR };
        let north = Self::north_height(cx);
        let matcher = self.pattern.as_ref().and_then(|_| self.search.shown_matcher());
        let theme = cx.theme();
        let background = if selected {
            // `HintUtil.RECENT_LOCATIONS_SELECTION_KEY`.
            let default = gpui::rgb(if theme.is_dark() { 0x383838 } else { 0xE9EEF5 });
            theme.scheme_color("RECENT_LOCATIONS_SELECTION").unwrap_or(default.into())
        } else {
            jolt_ui::current_theme::editor::background(theme)
        };
        let line = theme.scheme_color("METHOD_SEPARATORS_COLOR").unwrap_or_else(|| theme.color_or("Group.separatorColor", 0x515151));
        let foreground = jolt_ui::current_theme::editor::foreground(theme);
        let grey = theme.color_chain(&["Component.infoForeground", "Label.infoForeground"], 0x868A91);
        let panel = theme.color_chain(&["Panel.background"], 0x2B2D30);

        let mut title = ColoredCell::new(north)
            .insets(TITLE_INSETS.0, TITLE_INSETS.1)
            .font_size(Self::title_font_size(cx))
            .icon_gap(TITLE_ICON_GAP)
            .icon(item.icon)
            .append(Fragment::bold(item.name.clone(), foreground));
        if let Some(breadcrumbs) = item.breadcrumbs.as_ref().filter(|breadcrumbs| breadcrumbs.as_str() != item.name.as_ref()) {
            title = title.append(Fragment::new("  ", foreground)).append(Fragment::new(breadcrumbs.clone(), grey));
        }
        let title = jolt_ui::speed_search::highlight(title, 3, matcher.as_deref());
        // `GroupLayout.Alignment.BASELINE`: the baselines the components tell, for the title without its border.
        let label = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let time_height = ColoredCell::preferred_height(cx);
        let time_top =
            Self::title_metrics(cx).colored_component_baseline(north as i32) - label.colored_component_baseline(time_height as i32);
        let time = item.place.time.map(|time| {
            let text = format!(" {}", crate::log_view::pretty_date(time, &chrono::Local::now()));
            ColoredCell::new(time_height).append(Fragment::new(text, grey).smaller())
        });
        let time_width = time.as_ref().map_or(0., |time| time.preferred_width(window, cx));
        let time = time
            .map(|time| div().absolute().right(px(NORTH_GAP)).top(px(time_top as f32)).w(px(time_width)).h(px(time_height)).child(time));
        let north = div()
            .relative()
            .flex_none()
            .h(px(north))
            .overflow_hidden()
            .bg(panel)
            .child(
                div().absolute().left(px(NORTH_GAP)).right(px(2. * NORTH_GAP + time_width)).top_0().h_full().overflow_hidden().child(title),
            )
            .children(time);

        let matches = matcher.and_then(|matcher| matcher.matching_fragments(&item.text)).unwrap_or_default();
        let look = SnippetLook { background, foreground: item.is_empty.then_some(grey), matches: &matches };
        let lines = item.lines.len() as f32 * Excerpt::line_height(cx);
        let snippet = item.editor.update(cx, |editor, cx| editor.render_snippet(look, window, cx));
        div()
            .id(("recent-location", row))
            .w_full()
            .h(px(self.row_height(row, cx)))
            .flex()
            .flex_col()
            .bg(background)
            .when(separator > 0., |element| element.border_t(px(separator)).border_color(line))
            .child(north)
            .child(div().flex_none().h(px(lines)).pl(px(EDITOR_INSETS.0)).overflow_hidden().child(snippet))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    let (toggle, extend) = (event.modifiers.secondary(cx), event.modifiers.shift);
                    this.pressed = !toggle && !extend;
                    this.change(cx, |selection, viewport| list_selection::change_selection(selection, viewport, row, toggle, extend));
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                // A drag selects the row it is over (`BasicListUI`).
                if event.dragging() && this.pressed && this.selection.lead() != Some(row) {
                    this.change(cx, |selection, viewport| list_selection::change_selection(selection, viewport, row, false, false));
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                    let pressed = std::mem::take(&mut this.pressed);
                    if event.click_count > 1 && event.click_count.is_multiple_of(2) && (pressed || event.modifiers.modified()) {
                        this.selection = ListSelection::single(row);
                        this.go(cx);
                    }
                }),
            )
            .into_any_element()
    }

    fn render_list(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<_> = (0..self.shown.len()).map(|row| self.render_row(row, window, cx)).collect();
        // `ListWithFilter` puts UIBundle's `message.noMatchesFound` in place of the list's own empty text.
        let empty = self.shown.is_empty().then(|| {
            let bounds = self.scroll.bounds().size.map(f32::from);
            jolt_ui::status_text::status_text("No matches found".into(), bounds, true, window, cx)
        });
        let content = div()
            .id("recent-locations-list")
            .relative()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .when(!self.shown.is_empty(), |content| content.py(px(LIST_INSET)))
            .children(rows)
            .children(empty);
        scrollbar::vertical_pane(content, &self.scroll, &self.scrollbar, cx).size_full().into_any_element()
    }
}

impl SpeedSearchHost for RecentLocations {
    fn speed_search(&mut self) -> &mut SpeedSearch {
        &mut self.search
    }

    fn can_search(&self) -> bool {
        true
    }

    fn element_count(&self) -> usize {
        self.shown.len()
    }

    fn element_text(&self, index: usize, _: &App) -> Option<String> {
        self.shown.get(index).map(|&index| self.item_text(index))
    }

    fn selected_element(&self) -> Option<usize> {
        self.selection.min()
    }

    fn select_element(&mut self, index: usize, cx: &mut Context<Self>) {
        self.select(index, cx);
    }

    /// The list is filtered instead (`follow_search`).
    fn find_element(&mut self, _: &str, _: &App) -> Option<usize> {
        self.selection.min()
    }

    fn update_search_selection(&mut self, _: Option<usize>, cx: &mut Context<Self>) {
        cx.notify();
    }
}

impl Focusable for RecentLocations {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for RecentLocations {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_search(cx);
        let header = self.render_header(cx);
        let field = self.render_field(window, cx);
        let list = self.render_list(window, cx);
        let (this, focus, origin) = (cx.entity(), self.focus.clone(), self.origin.clone());
        let input = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                origin.set(bounds.origin);
                window.handle_input(&focus, SpeedSearchInput(this), cx);
            },
        );
        let element = Self::with_speed_search(div().id("recent-locations"), cx);
        let theme = cx.theme();
        element
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(jolt_ui::current_theme::editor::background(theme))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
            .child(input.absolute().top_0().left_0().size_full())
            .child(header)
            .children(field)
            .child(div().flex_1().min_h_0().child(list))
            .child(resize_zones(&self.mouse, MINIMUM_SIZE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_around_a_place() {
        let lines = |text: &str, line| lines_around(&Document::from_text(text), line);
        assert_eq!(lines("a\nb\nc\nd\ne\nf\ng", 3), 1..=5);
        // The lines missing at an end are taken from the other side.
        assert_eq!(lines("a\nb\nc\nd\ne\nf\ng", 0), 0..=4);
        assert_eq!(lines("a\nb\nc\nd\ne\nf\ng", 6), 3..=6);
        // Blank lines at the ends are left out.
        assert_eq!(lines("a\n\nc\n  \n\nf\ng", 2), 0..=2);
        assert_eq!(lines("a\n\nc\nd\n\nf\ng", 3), 2..=5);
        assert_eq!(lines("\n\n\n\n", 1), 0..=0);
        assert_eq!(lines("", 7), 0..=0);
    }

    #[test]
    fn typing_selects_the_closest_match() {
        let texts = ["a main.rs", "Main.rs x", "main", "main.rs"];
        assert_eq!(closest_match(texts.into_iter(), "main"), Some(2));
        assert_eq!(closest_match(texts.into_iter(), "main.r"), Some(1));
        assert_eq!(closest_match(texts.into_iter(), "x"), None);
    }

    #[test]
    fn breadcrumbs_go_inwards() {
        let symbol = |name: &str, range: Range<usize>, children| FileSymbol {
            name: name.into(),
            detail: None,
            kind: jolt_lsp::types::SymbolKind::FUNCTION,
            deprecated: false,
            start: range.start,
            range,
            children,
        };
        let symbols = [symbol("One", 0..10, vec![]), symbol("Two", 12..40, vec![symbol("new", 20..30, vec![])])];
        assert_eq!(breadcrumbs(&symbols, 25), ["Two", "new"]);
        assert_eq!(breadcrumbs(&symbols, 35), ["Two"]);
        assert!(breadcrumbs(&symbols, 11).is_empty());
    }
}
