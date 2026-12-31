// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - java/java-impl/src/com/intellij/codeInsight/hint/JavaImplementationTextSelectioner.java
// - platform/lang-impl/src/com/intellij/codeInsight/hint/DefinitionSwitcher.kt
// - platform/lang-impl/src/com/intellij/codeInsight/hint/ImplementationPopupManager.kt
// - platform/lang-impl/src/com/intellij/codeInsight/hint/ImplementationViewComponent.java
// - platform/lang-impl/src/com/intellij/codeInsight/hint/PsiImplementationViewSession.java
// - platform/lang-impl/src/com/intellij/codeInsight/hint/actions/ShowImplementationsAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/hint/actions/ShowRelatedElementsActionBase.java
// - platform/lang-impl/src/com/intellij/codeInsight/hint/actions/ShowTypeDefinitionAction.kt

//! Quick Definition and Quick Type Definition: a popup with the text of what is at the caret and of what implements it,
//! or of its type.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, Render, SharedString, Size, Styled as _, Task, WeakEntity, Window, div, point,
    px,
};
use jolt_editor::{Document, Editor, Excerpt};
use jolt_lsp::types::Range as Place;
use jolt_lsp::{Client, Destination, FileSymbol, Target};
use jolt_settings::window_state;
use jolt_syntax::Span;
use jolt_ui::action_toolbar::{ActionToolbar, BUTTON_HEIGHT};
use jolt_ui::combo_box::{self, ComboBox, ComboBoxEvent, ItemEnd};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts, ContextMenu};
use jolt_ui::popup_window::{self, PopupCornerType};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::window_mouse::{WindowMouse, resize_zones};
use jolt_ui::{ActionButton, ActiveTheme as _, FontMetrics, fonts};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use ropey::Rope;

use crate::documentation_popup::{self, Place as CaretPlace};
use crate::editor_area::{EditorArea, EditorAreaEvent};
use crate::language_servers::LanguageServers;
use crate::usage_view::{LanguageUsages, UsageSearch};

pub(crate) const ACTION: &str = "QuickImplementations";
pub(crate) const TYPE_ACTION: &str = "QuickTypeDefinition";
/// `DocumentationManager.JAVADOC_LOCATION_AND_SIZE`.
const DIMENSION_KEY: &str = "javadoc.popup";
/// `ImplementationViewComponent.setPreferredSize`.
const PREFERRED_SIZE: Size<f32> = Size { width: 600., height: 400. };
/// The least size of the window, that of its editor's scroll pane.
const MINIMUM: Size<f32> = Size { width: 18., height: 19. };
/// How long the popup waits for the implementations before it shows without them.
const WAIT: Duration = Duration::from_millis(300);
/// The toolbar panel's border, and that around a single declaration's name (`updateSingleEntryLabel`).
const TOOLBAR_INSET: f32 = 3.;
const NAME_INSETS: (f32, f32) = (4., 3.);
/// The editor's border, and its viewport's (`JBScrollPane.createIndentBorder`).
const EDITOR_INSETS: (f32, f32) = (12., 6.);
const VIEWPORT_INSET: f32 = 2.;
/// The border beside the number of the declaration shown (`DefinitionSwitcher.jbEmptyBorder`).
const COUNT_INSET: f32 = 2.;
const ICON_SIZE: f32 = 16.;
/// `JLabel.getIconTextGap`.
const ICON_GAP: f32 = 4.;

/// What is declared at a place (`ImplementationViewElement`).
#[derive(Clone)]
struct Declaration {
    target: Target,
    name: String,
    /// What it is declared in (`getContainingMemberOrSelf`).
    parent: Option<String>,
    text: String,
    colors: Vec<Span>,
}

/// The innermost symbol named at `offset`, and what that is in.
fn symbol_at(symbols: &[FileSymbol], offset: usize) -> Option<(&FileSymbol, Option<&FileSymbol>)> {
    let symbol = symbols.iter().find(|symbol| symbol.start == offset || symbol.range.contains(&offset))?;
    match symbol_at(&symbol.children, offset) {
        Some((found, parent)) => Some((found, parent.or(Some(symbol)))),
        None => (symbol.start == offset).then_some((symbol, None)),
    }
}

/// The innermost symbol around `offset`.
fn symbol_around(symbols: &[FileSymbol], offset: usize) -> Option<&FileSymbol> {
    let symbol = symbols.iter().find(|symbol| symbol.range.contains(&offset))?;
    symbol_around(&symbol.children, offset).or(Some(symbol))
}

/// `ImplementationViewComponent.getNewText`: the lines of what is declared in `range`, without the comments before it
/// (`JavaImplementationTextSelectioner`), as characters.
fn lines_of(document: &Document, comments: &[Range<usize>], range: Range<usize>) -> Range<usize> {
    let text = document.rope();
    let (mut start, mut end) = (range.start.min(text.len_chars()), range.end.min(text.len_chars()));
    // A whole file starts with its own.
    if range.start > 0 || range.end < text.len_chars() {
        loop {
            start += text.chars_at(start).take(end.saturating_sub(start)).take_while(|character| character.is_whitespace()).count();
            let byte = text.char_to_byte(start);
            match comments.iter().find(|comment| comment.start == byte) {
                Some(comment) if text.byte_to_char(comment.end) < end => start = text.byte_to_char(comment.end),
                _ => break,
            }
        }
    }
    while end > start && matches!(text.char(end - 1), '\n' | '\r') {
        end -= 1;
    }
    let (first, last) = (document.position_of(start).0, document.position_of(end).0);
    document.char_index(first, 0)..document.char_index(last, usize::MAX)
}

/// What is declared at the `targets`, some of which come with the ranges of all that is.
async fn declarations(
    targets: Vec<(Target, Option<Place>)>,
    clients: &[Client],
    editors: &WeakEntity<EditorArea>,
    cx: &mut AsyncApp,
) -> Vec<Declaration> {
    let places: Vec<_> = targets.iter().map(|(target, _)| target.clone()).collect();
    let texts = crate::navigation::texts(&places, editors, cx).await;
    let asked = texts.iter().filter_map(|(path, text)| {
        let found = clients.iter().find_map(|client| client.symbols_of(path, text.clone()))?;
        Some(async move { (path.clone(), found.await.unwrap_or_default()) })
    });
    let symbols: HashMap<MachinePathBuf, Vec<FileSymbol>> = futures::future::join_all(asked).await.into_iter().collect();
    let found = cx.background_spawn(async move {
        let mut documents: HashMap<MachinePathBuf, (Document, Vec<Range<usize>>)> = HashMap::new();
        let mut found = Vec::new();
        for (target, whole) in targets {
            let Some(text) = texts.get(&target.path) else { continue };
            let (document, comments) = documents.entry(target.path.clone()).or_insert_with(|| {
                let mut document = Document::from_text(&text.to_string());
                document.set_language(&target.path);
                document.parse(None);
                let comments = document.comments();
                (document, comments)
            });
            let Some(name) = jolt_lsp::to_offset(text, target.range.start) else { continue };
            let symbols = symbols.get(&target.path).map(Vec::as_slice).unwrap_or_default();
            let named = symbol_at(symbols, name);
            // A module, whose declaration is its file.
            let named_range = jolt_lsp::to_range(text, target.range).unwrap_or(name..name);
            let is_file = named_range == (0..0) || named_range == (0..text.len_chars());
            let whole = if is_file { Some(0..text.len_chars()) } else { whole.and_then(|range| jolt_lsp::to_range(text, range)) };
            let range = whole.or_else(|| named.map(|(symbol, _)| symbol.range.clone())).unwrap_or(name..name);
            let lines = lines_of(document, comments, range);
            let parent = match named {
                Some((_, parent)) => parent,
                None => symbol_around(symbols, name),
            };
            found.push((
                Declaration {
                    name: if is_file { file_name(&target.path) } else { target.name(text) },
                    parent: parent.map(|parent| parent.name.clone()),
                    text: text.slice(lines.clone()).to_string(),
                    colors: document.highlights(lines.clone()),
                    target,
                },
                lines,
                text.clone(),
            ));
        }
        found
    });
    let mut found = found.await;
    // Those of an open file are colored by meaning too.
    editors
        .update(cx, |editors, cx| {
            for (declaration, lines, text) in &mut found {
                let editor = editors.cached_editor(&declaration.target.path).map(|editor| editor.read(cx));
                if let Some(editor) = editor.filter(|editor| editor.document().rope().is_instance(text) || editor.document().rope() == text)
                {
                    declaration.colors = editor.colored(lines.clone());
                }
            }
        })
        .ok();
    let shift = |(mut declaration, lines, _): (Declaration, Range<usize>, Rope)| {
        let shown = |offset: usize| offset.clamp(lines.start, lines.end) - lines.start;
        for span in &mut declaration.colors {
            span.range = shown(span.range.start)..shown(span.range.end);
        }
        declaration.colors.retain(|span| !span.range.is_empty());
        declaration
    };
    found.into_iter().map(shift).collect()
}

/// Adds the places not known yet, those of the project at `root` first. Servers have no order of their own.
fn add(found: &mut Vec<(Target, Option<Place>)>, more: impl IntoIterator<Item = (Target, Option<Place>)>, root: &MachinePath) {
    let mut more: Vec<_> = more.into_iter().collect();
    more.sort_by_cached_key(|(target, _)| {
        (!target.path.starts_with(root), target.path.clone(), target.range.start.line, target.range.start.character)
    });
    for (target, whole) in more {
        if !found.iter().any(|(known, _)| *known == target) {
            found.push((target, whole));
        }
    }
}

/// Which one shows first: not the one the caret is in the file of, if the next is in another one.
fn first_shown(paths: &[&MachinePath], own: &MachinePath) -> usize {
    match paths {
        [first, second, ..] if *first == own && second != first => 1,
        _ => 0,
    }
}

/// `ShowImplementationsAction` and `ShowTypeDefinitionAction` at the caret of `editor`, which shows the file `path`. The
/// task is what waits for the servers.
pub(crate) fn show(
    action: &str,
    editor: &Entity<Editor>,
    path: MachinePathBuf,
    root: MachinePathBuf,
    servers: &Entity<LanguageServers>,
    editors: WeakEntity<EditorArea>,
    window: &mut Window,
    cx: &mut App,
) -> Task<()> {
    let types = action == TYPE_ACTION;
    let clients: Vec<Client> = servers.read(cx).clients_of(&path).cloned().collect();
    let offset = editor.read(cx).caret_offset();
    let ask = |destination| {
        let asked = clients.iter().filter_map(|client| client.links(destination, &path, offset));
        futures::future::join_all(asked.collect::<Vec<_>>())
    };
    let own = ask(if types { Destination::TypeDefinition } else { Destination::Definition });
    let implementations = (!types).then(|| ask(Destination::Implementation));
    let usages = LanguageUsages::at_caret(servers.downgrade(), &path, editor, cx).filter(|_| !types);
    let state = |editor: &Entity<Editor>, cx: &App| (editor.read(cx).document().clone(), editor.read(cx).caret_offset());
    let (editor, before) = (editor.clone(), state(editor, cx));
    window.spawn(cx, async move |cx| {
        let all = |answers: Vec<jolt_lsp::Links>| answers.into_iter().flat_map(jolt_lsp::Links::into_declarations);
        let implementations = implementations.map(|asked| cx.background_spawn(asked));
        let mut targets = Vec::new();
        add(&mut targets, all(own.await), &root);
        let mut rest = None;
        if let Some(mut asked) = implementations {
            let executor = cx.background_executor().clone();
            match gpui::FutureExt::with_timeout(&mut asked, WAIT, &executor).await {
                Ok(answers) => add(&mut targets, all(answers), &root),
                Err(_) => rest = Some(asked),
            }
        }
        let found = declarations(targets.clone(), &clients, &editors, cx).await;
        let shown = cx.update(|window, cx| {
            let now = state(&editor, cx);
            if found.is_empty() || !Arc::ptr_eq(&now.0, &before.0) || now.1 != before.1 {
                return None;
            }
            let paths: Vec<_> = found.iter().map(|found| found.target.path.as_path()).collect();
            let index = first_shown(&paths, &path);
            let place = CaretPlace::at_caret(editor.read(cx), window, cx);
            let popup = cx.new(|cx| QuickDefinition::new(found, index, place, root.clone(), editors.clone(), usages, window, cx));
            open(&popup, window, cx);
            Some(popup)
        });
        if let (Ok(Some(popup)), Some(rest)) = (shown, rest) {
            let known = targets.len();
            add(&mut targets, all(rest.await), &root);
            let more = declarations(targets.split_off(known), &clients, &editors, cx).await;
            if !more.is_empty() {
                cx.update(|_, cx| popup.update(cx, |popup, cx| popup.add(more, cx))).ok();
            }
        }
    })
}

/// `ImplementationViewComponent` in its popup.
pub(crate) struct QuickDefinition {
    declarations: Vec<Declaration>,
    index: usize,
    /// The files to choose from, where there are several.
    chooser: Option<Entity<ComboBox>>,
    viewer: Option<Entity<Editor>>,
    /// The declaration the viewer shows.
    viewed: Option<usize>,
    editors: WeakEntity<EditorArea>,
    /// What the declarations are of, for the Find tool window.
    usages: Option<LanguageUsages>,
    bounds: Bounds<Pixels>,
    root: MachinePathBuf,
    frame: AnyWindowHandle,
    window: Option<AnyWindowHandle>,
    focus: FocusHandle,
    menu: ContextMenu,
    mouse: Entity<WindowMouse>,
    closed: bool,
    _keys: gpui::Subscription,
}

fn open(popup: &Entity<QuickDefinition>, frame: &mut Window, cx: &mut App) {
    let display = frame.display(cx).map(|display| display.id());
    let options = popup_window::resizable_options(frame, popup.read(cx).bounds, display, MINIMUM);
    let border = popup_window::default_border(cx);
    let owned = popup_window::Owned::by(frame);
    let popup = popup.clone();
    cx.open_window(options, move |window, cx| {
        popup_window::configure(window, PopupCornerType::RoundedWindow, Some(border), cx);
        popup.update(cx, |this, cx| {
            let own = window.window_handle();
            this.window = Some(own);
            this.update_viewer(window, cx);
            popup_window::close_on_focus_lost(
                owned,
                window,
                cx,
                |this, cx| this.menu.is_open() || this.chooser.as_ref().is_some_and(|chooser| chooser.read(cx).is_open()),
                |this, cx| this.close(cx),
            );
            cx.observe_window_bounds(window, |this, window, cx| this.window_changed(window, cx)).detach();
        });
        let focus = popup.focus_handle(cx);
        window.focus(&focus, cx);
        popup
    })
    .detach();
}

fn message(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.CodeInsightBundle", key, args, cx).unwrap_or_default()
}

impl QuickDefinition {
    #[allow(clippy::too_many_arguments)]
    fn new(
        declarations: Vec<Declaration>,
        index: usize,
        place: CaretPlace,
        root: MachinePathBuf,
        editors: WeakEntity<EditorArea>,
        usages: Option<LanguageUsages>,
        frame: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kept = window_state::restore(&root, DIMENSION_KEY, frame, cx).map(|(_, bounds)| bounds.size.map(f32::from));
        let around = documentation_popup::frame_width(cx);
        let size = kept.unwrap_or(PREFERRED_SIZE.map(|length| length + around));
        let this = cx.weak_entity();
        // The shortcuts registered on the popup come before the keymap's actions.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            this.update(cx, |this, cx| {
                if this.window == Some(window.window_handle()) && this.key(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        let mut this = Self {
            declarations,
            index,
            chooser: None,
            viewer: None,
            viewed: None,
            editors,
            usages,
            bounds: place.bounds(size, frame, cx),
            root,
            frame: frame.window_handle(),
            window: None,
            focus: cx.focus_handle(),
            menu: ContextMenu::default(),
            mouse: cx.new(|_| WindowMouse::default()),
            closed: false,
            _keys: keys,
        };
        this.update_chooser(cx);
        this
    }

    /// `ImplementationViewComponent.update`, once more implementations are known.
    fn add(&mut self, more: Vec<Declaration>, cx: &mut Context<Self>) {
        self.declarations.extend(more);
        self.update_chooser(cx);
        cx.notify();
    }

    /// The combo box of several declarations, which shows what they are in if they all have one name.
    fn update_chooser(&mut self, cx: &mut Context<Self>) {
        let [first, _, ..] = &self.declarations[..] else { return };
        let names_differ = self.declarations.iter().any(|declaration| declaration.name != first.name);
        let text = |declaration: &Declaration| match &declaration.parent {
            Some(parent) if !names_differ => parent.clone().into(),
            _ => declaration.name.clone().into(),
        };
        let items: Vec<SharedString> = self.declarations.iter().map(text).collect();
        let files = self.declarations.iter().map(|declaration| Some(file_name(&declaration.target.path).into())).collect();
        let icons = self.declarations.iter().map(|declaration| Some(crate::project_view::file_icon_for(&declaration.target.path).into()));
        let icons = icons.collect();
        let ends = self.declarations.iter().map(|declaration| self.location(&declaration.target.path)).collect();
        let index = self.index;
        let chooser = self.chooser.get_or_insert_with(|| {
            let chooser = cx.new(|cx| ComboBox::new(Vec::new(), 0, cx));
            chooser.update(cx, |chooser, _| chooser.keep_list_background());
            cx.subscribe(&chooser, |this: &mut Self, _, ComboBoxEvent::Changed(index), cx| this.show_at(*index, cx)).detach();
            chooser
        });
        chooser.update(cx, |chooser, cx| {
            chooser.set_items(items, index, cx);
            chooser.set_secondary(files, cx);
            chooser.set_icons(icons, cx);
            chooser.set_ends(ends, cx);
        });
    }

    /// The module the file is in (`getLocationText`), here the project.
    fn location(&self, path: &MachinePath) -> ItemEnd {
        let name = path.starts_with(&self.root).then(|| self.root.file_name()).flatten();
        ItemEnd {
            icon: name.map(|_| "expui/nodes/module.svg".into()),
            text: name.unwrap_or_default().to_string_lossy().into_owned().into(),
        }
    }

    fn show_at(&mut self, index: usize, cx: &mut Context<Self>) {
        self.index = index;
        if let Some(chooser) = &self.chooser {
            chooser.update(cx, |chooser, cx| chooser.set_selected(index, cx));
        }
        cx.notify();
    }

    /// `DefinitionSwitcher.navigationAction`.
    fn go(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.declarations.len();
        self.show_at((self.index + if forward { 1 } else { count - 1 }) % count, cx);
    }

    /// `updateTextElement`.
    fn update_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewed == Some(self.index) {
            return;
        }
        self.viewed = Some(self.index);
        let declaration = &self.declarations[self.index];
        let focused = self.viewer.as_ref().is_some_and(|viewer| viewer.focus_handle(cx).is_focused(window));
        let (document, colors) = (Arc::new(Document::from_text(&declaration.text)), declaration.colors.clone());
        let viewer = cx.new(|cx| {
            let mut viewer = Excerpt::definition(document, window, cx);
            viewer.set_colors(colors, cx);
            viewer
        });
        if focused {
            window.focus(&viewer.focus_handle(cx), cx);
        }
        self.viewer = Some(viewer);
    }

    fn key(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.is_open() || self.chooser.as_ref().is_some_and(|chooser| chooser.read(cx).is_open()) {
            return false;
        }
        let plain = !stroke.modifiers.modified();
        match stroke.key.as_str() {
            "escape" if plain => self.close(cx),
            "left" if plain => self.go(false, cx),
            "right" if plain => self.go(true, cx),
            // `CommonShortcuts.getEditSource` and `ENTER`.
            "enter" if plain => self.edit_source(cx),
            _ if ActionKeystrokes::matches("EditSource", stroke, cx) => self.edit_source(cx),
            "tab" if !stroke.modifiers.control && !stroke.modifiers.alt && !stroke.modifiers.platform => self.move_focus(window, cx),
            _ => return false,
        }
        true
    }

    /// Between the combo box and the viewer, which are all that takes the focus.
    fn move_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(chooser), Some(viewer)) = (&self.chooser, &self.viewer) else { return };
        let (chooser, viewer) = (chooser.focus_handle(cx), viewer.focus_handle(cx));
        let next = if viewer.is_focused(window) { chooser } else { viewer };
        window.focus(&next, cx);
    }

    /// `EditSourceAction`: goes to the declaration.
    fn edit_source(&mut self, cx: &mut Context<Self>) {
        let (target, editors) = (self.declarations[self.index].target.clone(), self.editors.clone());
        self.close(cx);
        let frame = self.frame;
        cx.defer(move |cx| {
            frame
                .update(cx, |_, window, cx| {
                    editors.update(cx, |editors, cx| editors.navigate_to_target(&target, window, cx)).ok();
                })
                .ok();
        });
    }

    /// `ShowInFindWindowAction`.
    fn show_in_find_window(&mut self, cx: &mut Context<Self>) {
        if let Some(usages) = self.usages.clone() {
            let title = message("implementation.view.title", &[&usages.name], cx).to_string();
            let targets = self.declarations.iter().map(|declaration| declaration.target.clone()).collect();
            let search = UsageSearch::Language(usages.showing(targets, title));
            self.editors.update(cx, |_, cx| cx.emit(EditorAreaEvent::ShowUsages(search))).ok();
        }
        self.close(cx);
    }

    fn show_menu(&mut self, button: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut edit = ListItem::new("EditSource", message("quick.definition.edit.source", &[], cx)).icon("expui/general/edit.svg");
        edit.shortcut = ActionShortcuts::text("EditSource", cx);
        let mut entries = vec![ListEntry::Item(edit)];
        if self.usages.is_some() {
            let text = ActionTexts::message("messages.IdeBundle", "show.in.find.window.button.name", &[], cx).unwrap_or_default();
            entries.push(ListEntry::Item(ListItem::new("find", text).icon("expui/general/openInToolWindow.svg")));
        }
        // `AbstractPopup.defaultPointUnderneathOf`.
        let at = point(button.left() + px(2.), button.bottom());
        let chosen = |this: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            "EditSource" => this.edit_source(cx),
            _ => this.show_in_find_window(cx),
        };
        let entries = jolt_ui::list_popup::shown_icons(entries, cx);
        ContextMenu::show_list(self, |this| &mut this.menu, None, entries, at, chosen, window, cx);
    }

    /// `PopupResizeListener`: the size the user gives it is kept.
    fn window_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = window.bounds();
        let differs = |one: Pixels, other: Pixels| (one - other).abs() >= px(1.);
        let is_resized = differs(now.size.width, self.bounds.size.width) || differs(now.size.height, self.bounds.size.height);
        self.bounds = now;
        let Some(display) = window.display(cx).filter(|_| is_resized && !self.closed) else { return };
        let (root, frame) = (self.root.clone(), self.frame);
        cx.defer(move |cx| {
            frame.update(cx, |_, frame, cx| window_state::store_bounds(&root, DIMENSION_KEY, now, display.as_ref(), frame, cx)).ok();
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        if let Some(window) = self.window.take() {
            cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.remove_window())));
        }
    }

    /// `DefinitionSwitcher.createToolbar`.
    fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> ActionToolbar {
        let theme = cx.theme();
        let (font, count) = (fonts::ui_font(&theme.ui_font_family), self.declarations.len());
        // `JBUI.Fonts.toolbarFont`.
        let size = if cfg!(target_os = "macos") { fonts::small_font_size(theme.ui_font_size) } else { theme.ui_font_size };
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let text_width = |text: &str| f32::from(java_string_width(text, &font, size, window));
        // Room for the widest one. With many, they are as wide as those with as many digits as the last.
        let widest = (1..=count.min(9)).chain(count.saturating_sub(9).max(1)..=count).map(|index| text_width(&format!("{index}/{count}")));
        let width = widest.fold(0., f32::max) + 2. * COUNT_INSET;
        let text = SharedString::from(format!("{}/{count}", self.index + 1));
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        let x = width - COUNT_INSET - text_width(&text);
        let label = move |_: &mut Window, _: &mut App| {
            let top = metrics.top_for_baseline(metrics.label_baseline(0, BUTTON_HEIGHT as i32));
            let text = div().absolute().left(px(x)).top(top).line_height(metrics.line_height()).whitespace_nowrap().child(text.clone());
            div().relative().w(px(width)).h(px(BUTTON_HEIGHT)).font(font.clone()).text_size(size).text_color(color).child(text)
        };
        let button = |id: &'static str, icon: &'static str, key: &str, cx: &App| {
            ActionButton::new(id, icon).help(HelpTooltip::new(message(key, &[], cx)))
        };
        let back = button("definition-back", "expui/actions/playBack.svg", "quick.definition.back", cx)
            .on_click(cx.listener(|this, _, _, cx| this.go(false, cx)));
        let forward = button("definition-forward", "expui/actions/playForward.svg", "quick.definition.forward", cx)
            .on_click(cx.listener(|this, _, _, cx| this.go(true, cx)));
        let this = cx.weak_entity();
        let more = ActionButton::new("definition-more", "expui/general/moreVertical.svg").on_click_bounds(move |bounds, window, cx| {
            this.update(cx, |this, cx| this.show_menu(*bounds, window, cx)).ok();
        });
        let toolbar = ActionToolbar::new("definition-toolbar").insets_x(0., 0.).height(BUTTON_HEIGHT);
        toolbar.button(back).custom(width, move |window, cx| label(window, cx).into_any_element()).button(forward).button(more)
    }

    /// `updateSingleEntryLabel`: the only declaration's name, and where it is.
    fn render_name(&self, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let declaration = &self.declarations[self.index];
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let color = crate::file_statuses::FileStatuses::color(&declaration.target.path, cx).unwrap_or(foreground);
        let label = |icon: Option<SharedString>, text: SharedString, color| {
            let icon_y = ((metrics.height as f32 - ICON_SIZE) / 2.).floor();
            div()
                .flex()
                .h(px(metrics.height as f32))
                .gap(px(ICON_GAP))
                .children(icon.map(|icon| div().flex_none().mt(px(icon_y)).size(px(ICON_SIZE)).child(jolt_ui::icon(icon))))
                .child(
                    div()
                        .relative()
                        .top(metrics.top_for_baseline(metrics.ascent))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .text_color(color)
                        .child(text),
                )
        };
        let location = self.location(&declaration.target.path);
        let icon = crate::project_view::file_icon_for(&declaration.target.path);
        div()
            .px(px(NAME_INSETS.1))
            .py(px(NAME_INSETS.0))
            .flex()
            .font(fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .child(label(Some(icon.into()), declaration.name.clone().into(), color).flex_1().min_w_0().overflow_hidden())
            .child(label(location.icon, location.text, foreground).flex_none())
    }
}

fn file_name(path: &MachinePath) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

impl Focusable for QuickDefinition {
    /// `getPreferredFocusableComponent`.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match (&self.chooser, &self.viewer) {
            (Some(chooser), _) => chooser.focus_handle(cx),
            (None, Some(viewer)) => viewer.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl Render for QuickDefinition {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.update_viewer(window, cx);
        let border = popup_window::default_content_border(cx);
        let toolbar = self.toolbar(window, cx);
        let toolbar_width = toolbar.preferred_width(cx.theme());
        let width = f32::from(window.viewport_size().width) - documentation_popup::frame_width(cx) - 2. * TOOLBAR_INSET - toolbar_width;
        let name = match &self.chooser {
            Some(chooser) => {
                chooser.update(cx, |chooser, _| chooser.set_width(width.max(0.)));
                div().h(px(combo_box::height(cx))).child(chooser.clone())
            }
            None => self.render_name(cx),
        };
        let header = div()
            .flex_none()
            .w_full()
            .p(px(TOOLBAR_INSET))
            .flex()
            .items_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, window, cx| this.mouse.update(cx, |mouse, cx| mouse.press_to_move(event, window, cx))),
            )
            .child(name.flex_1().min_w_0().overflow_hidden())
            .child(div().flex_none().w(px(toolbar_width)).child(toolbar));
        let background = jolt_ui::documentation_pane::background(cx);
        let content = div().size_full().flex().flex_col().bg(cx.theme().color_or("Panel.background", 0x191A1C)).child(header).child(
            div()
                .flex_1()
                .min_h_0()
                .bg(background)
                .py(px(EDITOR_INSETS.0 + VIEWPORT_INSET))
                .px(px(EDITOR_INSETS.1 + VIEWPORT_INSET))
                .children(self.viewer.clone()),
        );
        div()
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .when(self.closed, |root| root.invisible())
            .child(popup_window::bordered(border, content))
            .child(resize_zones(&self.mouse, MINIMUM))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(text: &str, wanted: &str) -> String {
        let mut document = Document::from_text(text);
        document.set_language(MachinePath::new("a.rs"));
        document.parse(None);
        let start = text.find(wanted).unwrap();
        let start = text[..start].chars().count();
        let lines = lines_of(&document, &document.comments(), start..start + wanted.chars().count());
        document.rope().slice(lines).to_string()
    }

    #[test]
    fn a_declaration_shows_without_the_comments_before_it() {
        let text = "mod a {\n    /// One.\n    // Two.\n    #[test]\n    fn b() {\n        // Three.\n    }\n}\n";
        let wanted = "/// One.\n    // Two.\n    #[test]\n    fn b() {\n        // Three.\n    }\n";
        assert_eq!(declared(text, wanted), "    #[test]\n    fn b() {\n        // Three.\n    }");
        // All of the line shows.
        assert_eq!(declared("let one = 1; // It.\n", "one"), "let one = 1; // It.");
        // A file keeps its comments.
        assert_eq!(declared("// A.\nfn a() {}\n", "// A.\nfn a() {}\n"), "// A.\nfn a() {}");
    }

    #[test]
    fn symbols_by_their_names() {
        let symbol = |name: &str, range: Range<usize>, start, children| FileSymbol {
            name: name.into(),
            detail: None,
            kind: jolt_lsp::types::SymbolKind::FUNCTION,
            deprecated: false,
            range,
            start,
            children,
        };
        let symbols = [symbol("a", 0..50, 4, vec![symbol("b", 10..30, 13, Vec::new())])];
        let at = |offset| symbol_at(&symbols, offset).map(|(found, parent)| (found.name.clone(), parent.map(|parent| parent.name.clone())));
        assert_eq!(at(4), Some(("a".into(), None)));
        assert_eq!(at(13), Some(("b".into(), Some("a".into()))));
        assert_eq!(at(20), None);
        assert_eq!(symbol_around(&symbols, 20).map(|found| found.name.as_str()), Some("b"));
    }

    #[test]
    fn a_declaration_elsewhere_shows_first() {
        let (a, b) = (MachinePath::new("/a"), MachinePath::new("/b"));
        assert_eq!(first_shown(&[a, b], a), 1);
        assert_eq!(first_shown(&[a, a, b], a), 0);
        assert_eq!(first_shown(&[b, a], a), 0);
        assert_eq!(first_shown(&[a], a), 0);
    }
}
