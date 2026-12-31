// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/RecentLocationsAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/RecentLocationsDataModel.kt
// - platform/platform-impl/src/com/intellij/ide/actions/RecentLocationsRenderer.java

//! Recent Locations: the places the caret was at, or only those edited, each with the lines around it.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    InteractiveElement as _, IntoElement, Keystroke, MouseButton, ParentElement as _, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, canvas, div, point, px, size,
};
use jolt_editor::{Document, Editor, Excerpt, SnippetLook};
use jolt_lsp::FileSymbol;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::colored_text::{CellFont, ColoredCell, Fragment};
use jolt_ui::list_filter::{self, ListFilter};
use jolt_ui::list_selection::{self, KeyMove, ListSelection, Viewport};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts};
use jolt_ui::popup_window::{self, PopupCornerType};
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::speed_search::{SpeedSearch, SpeedSearchHost, SpeedSearchInput};
use jolt_ui::text_metrics::FontMetrics;
use jolt_ui::window_mouse::{WindowMouse, resize_zones};
use jolt_ui::{ActiveTheme as _, Theme};
use jolt_util::machine_path::MachinePathBuf;

use crate::editor_area::{EditorArea, disk};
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

/// Whose places the popup shows (`showPopup`'s supplier and remover).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Source {
    #[default]
    History,
    /// The scratch files (`ScratchFileActions.ShowFilesPopupAction`).
    Scratches,
}

pub(crate) enum RecentLocationsEvent {
    /// Go to these places, one after another.
    Go(Vec<Place>),
    /// Open these files, wherever their carets are.
    Open(Vec<MachinePathBuf>),
    Delete(Vec<MachinePathBuf>),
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

impl Item {
    /// What typing looks for.
    fn searched(&self) -> String {
        let breadcrumbs = self.breadcrumbs.as_deref().unwrap_or(&self.name);
        format!("{breadcrumbs} {} {}", self.name, self.text)
    }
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

fn message(key: &str, cx: &App) -> SharedString {
    ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_default()
}

fn scratch_message(key: &str, cx: &App) -> SharedString {
    crate::main_menu::message("messages.LangBundle", key, &[], cx).into()
}

pub(crate) struct RecentLocations {
    root: MachinePathBuf,
    area: WeakEntity<EditorArea>,
    servers: WeakEntity<LanguageServers>,
    source: Source,
    only_edited: bool,
    items: Vec<Item>,
    /// The items there were when the header was last told (`titleUpdater`).
    count: usize,
    selection: ListSelection,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
    /// Whether a press on a row goes on, which selects the rows it is dragged over.
    pressed: bool,
    filter: ListFilter,
    origin: Rc<Cell<gpui::Point<Pixels>>>,
    focus: FocusHandle,
    frame: AnyWindowHandle,
    window: Option<AnyWindowHandle>,
    mouse: Entity<WindowMouse>,
    closed: bool,
    /// Reads the files of the places.
    loading: Option<gpui::Task<()>>,
    /// The colors and breadcrumbs being found out.
    finding: Vec<gpui::Task<()>>,
    _keys: gpui::Subscription,
}

impl EventEmitter<RecentLocationsEvent> for RecentLocations {}

/// `RecentLocationsAction.showPopup`.
pub(crate) fn show(
    root: MachinePathBuf,
    area: WeakEntity<EditorArea>,
    servers: WeakEntity<LanguageServers>,
    shown: (Source, bool),
    window: &mut Window,
    cx: &mut App,
) -> Entity<RecentLocations> {
    let frame = window.window_handle();
    let popup = cx.new(|cx| RecentLocations::new(root.clone(), area, servers, shown, frame, cx));
    let stored = jolt_settings::window_state::restore(&root, DIMENSION_KEY, window, cx);
    let (display, bounds) = match stored {
        Some((display, bounds)) => (Some(display), bounds),
        None => {
            let origin = popup_window::centered(window.bounds(), DEFAULT_SIZE, cx);
            (window.display(cx).map(|display| display.id()), Bounds::new(origin, DEFAULT_SIZE.map(px)))
        }
    };
    let options = popup_window::resizable_options(window, bounds, display, MINIMUM_SIZE);
    let theme = cx.theme();
    // `topPanel.getBackground()`: a `CaptionPanel` paints the header's background, but has none itself, so it tells its parent's.
    let border = if cfg!(target_os = "macos") && theme.is_dark() {
        theme.color_or("Panel.background", 0x191A1C)
    } else {
        popup_window::default_border(cx)
    };
    let owned = popup_window::Owned::by(window);
    let content = popup.clone();
    cx.open_window(options, move |window, cx| {
        popup_window::configure(window, PopupCornerType::RoundedWindow, Some(border), cx);
        content.update(cx, |this, cx| {
            let own = window.window_handle();
            this.window = Some(own);
            this.load(window, cx);
            let field = this.filter.field().focus_handle(cx);
            // The field can't have the focus (`setFocusable(false)`).
            cx.on_focus(&field, window, |this, window, cx| window.focus(&this.focus, cx)).detach();
            popup_window::close_on_focus_lost(owned, window, cx, |_, _| false, |this, cx| this.close(cx));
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
        root: MachinePathBuf,
        area: WeakEntity<EditorArea>,
        servers: WeakEntity<LanguageServers>,
        (source, only_edited): (Source, bool),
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
            source,
            only_edited,
            items: Vec::new(),
            count: 0,
            selection: ListSelection::new(),
            scroll,
            scrollbar,
            pressed: false,
            filter: ListFilter::new(0, cx),
            origin: Rc::default(),
            focus: cx.focus_handle(),
            frame,
            window: None,
            mouse: cx.new(|_| WindowMouse::default()),
            closed: false,
            loading: None,
            finding: Vec::new(),
            _keys: keys,
        }
    }

    /// `updateModel`: takes the places anew, with nothing typed and the first one selected.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(area) = self.area.upgrade() else { return };
        match self.source {
            Source::History => {
                let places = area.read(cx).recent_places(self.only_edited, cx);
                self.load_places(places, window, cx);
            }
            Source::Scratches => {
                let files = crate::scratches::files(cx);
                self.loading = crate::workers::then_in(files, self, window, cx, |this, files, window, cx| {
                    let Some(area) = this.area.upgrade() else { return };
                    let edited = this.only_edited.then(|| area.read(cx).edited_files());
                    let files = files.into_iter().map(|file| file.path);
                    let shown = files.filter(|file| edited.as_ref().is_none_or(|edited| edited.contains(file)));
                    let places = shown.map(|path| Place { path, line: 0, column: 0, time: None, view: None }).collect();
                    this.load_places(places, window, cx);
                });
            }
        }
    }

    /// Shows `places` once their files' texts are there.
    fn load_places(&mut self, places: Vec<Place>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(area) = self.area.upgrade() else { return };
        let mut documents = HashMap::new();
        let mut unread = Vec::new();
        for Place { path, .. } in &places {
            match area.read(cx).cached_editor(path) {
                Some(editor) => _ = documents.insert(path.clone(), editor.read(cx).document().clone()),
                None if unread.contains(path) => {}
                None => unread.push(path.clone()),
            }
        }
        let read = disk::texts(&self.root, unread, cx);
        self.loading = crate::workers::then_in(read, self, window, cx, move |this, read, window, cx| {
            documents.extend(read);
            this.show_places(places, &documents, window, cx);
        });
    }

    fn show_places(
        &mut self,
        places: Vec<Place>,
        documents: &HashMap<MachinePathBuf, Arc<Document>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut items = Vec::new();
        for place in places {
            let Some(document) = documents.get(&place.path).cloned() else { continue };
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
        self.filter.reset(self.count);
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

    /// `onSpeedSearchPatternChanged`, once the text typed has changed.
    fn follow_search(&mut self, cx: &mut Context<Self>) {
        let before = self.selection.min().and_then(|row| self.filter.shown().get(row)).copied();
        let found = self.filter.follow(self.items.len(), |index| self.items[index].searched(), before, cx);
        if let Some(found) = found {
            self.selection = ListSelection::new();
            if let Some(row) = found {
                self.select(row, cx);
            }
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
        let lines = self.items[self.filter.shown()[row]].lines.len() as f32 * Excerpt::line_height(cx);
        separator + Self::north_height(cx) + lines + EDITOR_INSETS.1
    }

    fn viewport(&self, cx: &App) -> Viewport {
        let ends = (0..self.filter.shown().len()).scan(0., |end, row| {
            *end += self.row_height(row, cx);
            Some(*end)
        });
        Viewport {
            offset: -f32::from(self.scroll.offset().y),
            height: f32::from(self.scroll.bounds().size.height),
            row_height: 1.,
            rows: self.filter.shown().len(),
            is_list: true,
            inset: LIST_INSET,
            bar_room: 0.,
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
            "escape" if plain && self.filter.search.is_active() => self.hide_search(cx),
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
        self.selection.rows().filter_map(|row| self.filter.shown().get(row)).map(|&index| self.items[index].place.clone()).collect()
    }

    /// `navigateToSelected`: to each selected place, the first one last.
    fn go(&mut self, cx: &mut Context<Self>) {
        let mut places = self.selected_places();
        places.reverse();
        self.close(cx);
        cx.emit(match self.source {
            Source::History => RecentLocationsEvent::Go(places),
            Source::Scratches => RecentLocationsEvent::Open(places.into_iter().map(|place| place.path).collect()),
        });
    }

    /// `removeItems`: takes the selected places out of the history.
    fn remove_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let places = self.selected_places();
        let Some(first) = self.selection.min().filter(|_| !places.is_empty()) else { return };
        let edited = self.only_edited;
        if self.source == Source::Scratches {
            cx.emit(RecentLocationsEvent::Delete(places.into_iter().map(|place| place.path).collect()));
            // Once they are gone.
            return cx.defer_in(window, move |this, window, cx| this.removed(first, window, cx));
        }
        self.area.update(cx, |area, _| area.remove_places(edited, &places)).ok();
        self.removed(first, window, cx);
    }

    /// `updateModel`, with the row selected that is now where the first one removed was.
    fn removed(&mut self, first: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.load(window, cx);
        // Before the list is drawn again, for `hide_search` changes it.
        self.follow_search(cx);
        if !self.filter.shown().is_empty() {
            self.select(
                if first < self.filter.shown().len() { first } else { first.saturating_sub(1).min(self.filter.shown().len() - 1) },
                cx,
            );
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
        let title = match (self.source, self.only_edited) {
            (Source::History, false) => message("recent.locations.popup.title", cx),
            (Source::History, true) => message("recent.locations.changed.locations", cx),
            (Source::Scratches, false) => scratch_message("scratch.file.popup.title", cx),
            (Source::Scratches, true) => scratch_message("scratch.file.popup.changed.title", cx),
        };
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let grey = theme.color_chain(&["Component.infoForeground", "Label.infoForeground"], 0x868A91);
        let height = HEADER_HEIGHT - 2. * HEADER_INSETS.0;
        let title =
            ColoredCell::new(height).append(Fragment::bold(title, foreground)).append(Fragment::new(format!("  ({})", self.count), grey));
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

    fn render_row(&self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let item = &self.items[self.filter.shown()[row]];
        let selected = self.selection.contains(row);
        let separator = if row == 0 { 0. } else { SEPARATOR };
        let north = Self::north_height(cx);
        let matcher = self.filter.matcher();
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
            .font(CellFont::label(Self::title_font_size(cx), cx))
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
            let text = format!(" {}", jolt_ui::date_format::pretty_date(time, &chrono::Local::now()));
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
        let rows: Vec<_> = (0..self.filter.shown().len()).map(|row| self.render_row(row, window, cx)).collect();
        let empty = self.filter.shown().is_empty().then(|| {
            let bounds = self.scroll.bounds().size.map(f32::from);
            jolt_ui::status_text::status_text(list_filter::NO_MATCHES.into(), bounds, true, window, cx)
        });
        let content = div()
            .id("recent-locations-list")
            .relative()
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .when(!self.filter.shown().is_empty(), |content| content.py(px(LIST_INSET)))
            .children(rows)
            .children(empty);
        scrollbar::vertical_pane(content, &self.scroll, &self.scrollbar, cx).size_full().into_any_element()
    }
}

impl SpeedSearchHost for RecentLocations {
    fn speed_search(&mut self) -> &mut SpeedSearch {
        &mut self.filter.search
    }

    fn can_search(&self) -> bool {
        true
    }

    fn element_count(&self) -> usize {
        self.filter.shown().len()
    }

    fn element_text(&self, index: usize, _: &App) -> Option<String> {
        self.filter.shown().get(index).map(|&index| self.items[index].searched())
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
        let this = cx.weak_entity();
        let clear = move |_: &mut Window, cx: &mut App| drop(this.update(cx, |this, cx| this.hide_search(cx)));
        let field = self.filter.render_field(f32::from(window.viewport_size().width), clear, cx);
        let list = self.render_list(window, cx);
        let (this, focus, origin) = (cx.entity(), self.focus.clone(), self.origin.clone());
        let input = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                origin.set(bounds.origin);
                jolt_ui::ide_scale::handle_input(window, &focus, SpeedSearchInput(this), cx);
            },
        );
        let element = Self::with_speed_search_keys(div().id("recent-locations"), cx);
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
