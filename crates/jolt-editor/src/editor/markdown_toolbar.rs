// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/codeInsight/hint/HintManagerImpl.java
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/FloatingToolbar.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/MarkdownActionPromoter.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/BaseToggleStateAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/CreateOrChangeListPopupAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/MarkdownCreateLinkAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/SetHeaderLevelAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/floating/MarkdownFloatingToolbar.kt

//! What the toolbar over the selected text of a Markdown file has: the level of a heading, bold and the like, a link, and lists. Its
//! actions have shortcuts too, in Markdown files only.

use std::ops::Range;

use gpui::FontWeight;
use jolt_ui::hint_toolbar::{HintButton, HintToolbar};
use jolt_ui::keep_popup::Toggles;
use jolt_ui::list_popup::{ItemFont, ListEntry, ListItem, ListPopup, ListStyle};
use jolt_ui::popup_menu::{ActionGroups, ActionTexts, MenuEntry, MenuIcon};

use super::selection_toolbar::PLACE;
use super::*;
use crate::markdown_styling::{Draft, LIST_KINDS, ListKind, State, Style, Styling, client, is_ignored};

const HEADING: &str = "Markdown.Styling.SetHeaderLevel";
const LISTS: &str = "Markdown.Styling.CreateOrChangeList";
const LINK: &str = "Markdown.Styling.CreateLink";
/// The actions with shortcuts.
pub const ACTIONS: [&str; 5] = [Style::ACTIONS[0].1, Style::ACTIONS[1].1, Style::ACTIONS[2].1, Style::ACTIONS[3].1, LINK];
/// Where these are bound.
pub const KEY_CONTEXT: &str = "Editor && Markdown";

const BUNDLE: &str = "messages.MarkdownBundle";
/// The rows of the headings' menu and the buttons for lists, before the level or the kind's place.
const LEVEL_ROW: &str = "Markdown.Level.";
const LIST_BUTTON: &str = "Markdown.List.";
/// `FloatingToolbar.getHintPosition`'s `verticalGap`.
const GAP: f32 = 2.;
/// `JBUI.Fonts.toolbarSmallComboBoxFont`: a label's font of 11 where that is 13.
const SMALL_FONT_SHIFT: f32 = -2.;
/// `VirtualFileManagerCore.getMaxFileSizeForIntellisense`: larger files have no PSI, in bytes.
const LARGEST: usize = 2_500 * 1024;

fn styling_of(id: &str) -> Option<Styling> {
    if id == LINK { Some(Styling::Link) } else { Style::from_action(id).map(Styling::Style) }
}

fn message(key: &str, parameters: &[&str], cx: &App) -> SharedString {
    ActionTexts::message(BUNDLE, key, parameters, cx).unwrap_or_default()
}

fn level_name(level: u8, cx: &App) -> SharedString {
    match level {
        0 => message("markdown.header.level.popup.normal.action.text", &[], cx),
        1 => message("markdown.header.level.popup.title.action.text", &[], cx),
        2 => message("markdown.header.level.popup.subtitle.action.text", &[], cx),
        _ => message("markdown.header.level.popup.heading.action.text", &[&(level - 2).to_string()], cx),
    }
}

fn list_name(kind: ListKind, cx: &App) -> SharedString {
    let key = match kind {
        ListKind::Bullets => "markdown.create.list.popup.unordered.action.text",
        ListKind::Numbers => "markdown.create.list.popup.ordered.action.text",
        ListKind::Tasks => "markdown.create.list.popup.checkmark.action.text",
    };
    message(key, &[], cx)
}

fn list_icon(kind: ListKind) -> &'static str {
    match kind {
        ListKind::Bullets => "expui/editorActions/bulletList.svg",
        ListKind::Numbers => "expui/editorActions/numberedList.svg",
        ListKind::Tasks => "expui/editorActions/checkmarkList.svg",
    }
}

/// `SetHeaderLevelAction.obtainFontForLevel`.
fn font_of_level(level: u8, cx: &App) -> ItemFont {
    let theme = cx.theme();
    let (bigger, weight) = match level {
        1 => (5., FontWeight::BOLD),
        2 => (3., FontWeight::BOLD),
        3 => (2., FontWeight::BOLD),
        4 => (0., FontWeight::BOLD),
        _ => (0., FontWeight::NORMAL),
    };
    let font = gpui::Font { weight, ..jolt_ui::fonts::ui_font(&theme.ui_font_family) };
    ItemFont { font, size: Some(theme.ui_font_size + px(SMALL_FONT_SHIFT + bigger)), counts: true }
}

impl Editor {
    pub fn set_client_plugins(&mut self, session: jolt_plugins::client::SharedSession) {
        self.plugins = std::cell::OnceCell::from(session);
    }

    fn client_plugins(&self) -> &jolt_plugins::client::SharedSession {
        // Standalone editors have no project.
        self.plugins.get_or_init(|| Rc::new(RefCell::new(jolt_plugins::client::Runtime::new(Default::default()).session())))
    }

    pub(super) fn key_context(&self) -> &'static str {
        if self.is_markdown() { "Editor Markdown" } else { "Editor" }
    }

    fn char_carets(&self) -> Vec<CaretState<usize>> {
        self.carets().into_iter().map(|own| own.moved(|at| self.char_index(at))).collect()
    }

    /// What is on, and what can be done now; none where nothing is ever.
    fn markdown_states<const N: usize>(&self, stylings: [Styling; N]) -> [State; N] {
        if !self.is_markdown() || self.document.rope().len_bytes() > LARGEST {
            return [State::default(); N];
        }
        client::states(&mut self.client_plugins().borrow_mut(), &self.document, &self.char_carets(), stylings).unwrap_or_else(|error| {
            log::error!("Cannot query Markdown actions: {error:#}");
            [State::default(); N]
        })
    }

    /// `hasIgnoredParent`, for the toolbar.
    pub(super) fn is_selection_of_code(&self) -> bool {
        let (start, end) = self.selected_chars();
        self.document.rope().len_bytes() > LARGEST || is_ignored(&self.document, &(start..end))
    }

    /// Whether an action of the Markdown plugin can be performed now, and whether it is on; none for another action.
    pub fn markdown_action(&self, id: &str) -> Option<(bool, bool)> {
        let [state] = self.markdown_states([styling_of(id)?]);
        Some((state.enabled && !self.viewer, state.on))
    }

    /// The same for all of them; none in a file that isn't Markdown.
    pub fn markdown_actions(&self) -> Option<[(bool, bool); ACTIONS.len()]> {
        let stylings = ACTIONS.map(|id| styling_of(id).expect("each has one"));
        self.is_markdown().then(|| self.markdown_states(stylings).map(|state| (state.enabled && !self.viewer, state.on)))
    }

    /// Performs an action of the Markdown plugin. One that isn't enabled leaves its shortcut to the others with the same
    /// (`MarkdownActionPromoter`), such as Go to Declaration. False for another action.
    pub(super) fn perform_in_markdown(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(styling) = styling_of(id) else { return false };
        match self.markdown_action(id) {
            Some((true, _)) => self.style_markdown(styling, ActionTexts::text(id, None, cx), window, cx),
            _ => cx.propagate(),
        }
        true
    }

    fn style_markdown(&mut self, styling: Styling, name: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        self.style_plugin("markdown", styling.id().into(), name, window, cx);
    }

    fn style_plugin(
        &mut self,
        plugin: &'static str,
        id: SharedString,
        name: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let change = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            this.end_command();
            this.in_named_command(name, |this| this.change_styling(plugin, &id, cx));
        };
        self.change_with_access(change, window, cx);
    }

    fn change_styling(&mut self, plugin: &'static str, id: &str, cx: &mut Context<Self>) {
        let old = self.document.clone();
        let mut draft = Draft::new(&old, self.char_carets());
        if self.viewer || old.rope().len_bytes() > LARGEST {
            return;
        }
        if let Err(error) =
            client::perform(&mut self.client_plugins().borrow_mut(), plugin, id, &old, &mut draft, || self.copied_address(cx))
        {
            log::error!("{plugin} formatting failed: {error:#}");
            return;
        }
        let (start, removed, inserted) = commands::difference(&old.contents(), &draft.document.contents());
        let edit: [(Range<usize>, String); 1] = [(start..start + removed.chars().count(), inserted)];
        if edit[0].0.is_empty() && edit[0].1.is_empty() {
            return;
        }
        let followed = self.before_edits(&edit, cx).with_carets(draft.carets);
        self.make_edits(&edit, followed, cx);
    }

    /// `MarkdownCreateLinkAction.getLinkDestinationInClipboard`: an address, or a file's path from the file's folder.
    fn copied_address(&self, cx: &App) -> Option<String> {
        let copied = jolt_ui::clipboard::read(cx)?;
        let copied = copied.trim();
        let is_file = || {
            let folder = self.document.path().and_then(|path| path.parent());
            !copied.is_empty()
                && !copied.contains('\n')
                && folder.is_some_and(|folder| jolt_ui::files::kind(&folder.join(copied), cx) != jolt_ui::files::FileKind::Missing)
        };
        let address = crate::smart_keys::markdown_pasting::address(copied);
        address.map(str::to_owned).or_else(|| is_file().then(|| copied.to_owned()))
    }

    /// The buttons as they are for the text and what is selected now.
    pub(super) fn plugin_buttons(&self, plugin: &'static str, group: &str, cx: &App) -> Vec<HintButton> {
        if self.document.rope().len_bytes() > LARGEST {
            return Vec::new();
        }
        let entries = ActionGroups::entries_at(group, PLACE, cx);
        let ids: Vec<&str> = entries
            .iter()
            .filter_map(|entry| match entry {
                MenuEntry::Item(item) => Some(item.id.as_ref()),
                _ => None,
            })
            .collect();
        let states = match client::query(&mut self.client_plugins().borrow_mut(), plugin, &self.document, &self.char_carets(), &ids) {
            Ok(states) => states,
            Err(error) => {
                log::error!("Cannot query {plugin} toolbar: {error:#}");
                return Vec::new();
            }
        };
        let mut actions = states.into_iter();
        let mut buttons = Vec::new();
        let mut separated = false;
        for entry in entries {
            let MenuEntry::Item(item) = entry else {
                separated = !buttons.is_empty();
                continue;
            };
            let state = actions.next().expect("one state per item");
            let button = match &*item.id {
                HEADING if plugin == "markdown" => {
                    let levels = self.markdown_states([0, 1, 2, 3, 4, 5, 6].map(Styling::Heading));
                    let on = levels.iter().position(|state| state.on).map(|level| level as u8);
                    let state = levels[on.unwrap_or(0) as usize];
                    HintButton::new(HEADING, level_name(on.unwrap_or(0), cx)).menu().arrow().enabled(state.enabled).selected(state.on)
                }
                LISTS if plugin == "markdown" => {
                    let lists = self.markdown_states(LIST_KINDS.map(Styling::List));
                    let on = lists.iter().position(|state| state.on).map(|i| LIST_KINDS[i]);
                    let kind = on.unwrap_or(ListKind::Bullets);
                    HintButton::new(LISTS, list_name(kind, cx)).icon(list_icon(kind)).selected(on.is_some()).renamed()
                }
                id => {
                    let mut button = HintButton::new(item.id.clone(), item.text.clone());
                    if let MenuIcon::Path(path) = &item.icon {
                        button = button.icon(path.clone());
                    }
                    if plugin == "markdown" && id == LINK && state.on {
                        button.text = message("action.Markdown.Styling.CreateLink.unwrap.text", &[], cx);
                        button = button.renamed();
                    }
                    button.enabled(state.enabled).selected(state.on)
                }
            };
            buttons.push(if std::mem::take(&mut separated) { button.separated() } else { button });
        }
        buttons
    }

    /// `FloatingToolbar.getHintPosition`: over the caret's line, two buttons to the left of the caret.
    pub(super) fn plugin_toolbar_place(&self, cx: &App) -> impl Fn(f32) -> Point<Pixels> + use<> {
        // `ActionToolbar.getMaxButtonHeight`, a button's with its insets.
        let button = jolt_ui::action_toolbar::BUTTON_HEIGHT;
        let caret = self.position_of(self.caret_offset());
        let shown = self.projection(cx).as_ref().map_or(caret, |view| view.visual(caret));
        let x = self.text_x(cx) + px(self.x_of_shown(shown, cx).trunc()) - self.scroll.x;
        let y = self.metrics(cx).line_height_px() * shown.line as f32 - self.scroll.y;
        let at = self.painted.get().origin + point(x - px(2. * button), y);
        move |height| at - point(px(0.), px(height + GAP))
    }

    /// A button of Markdown's toolbar, or of the one with the kinds of lists, was pressed.
    pub(super) fn press_plugin_toolbar(
        &mut self,
        toolbar: &Entity<HintToolbar>,
        id: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((plugin, _)) = self.plugin_toolbar() else { return };
        match &*id {
            HEADING if plugin == "markdown" => self.show_heading_levels(toolbar, id, window, cx),
            LISTS if plugin == "markdown" => self.show_kinds_of_lists(toolbar, window, cx),
            _ => {
                if plugin == "markdown"
                    && let Some(kind) = id.strip_prefix(LIST_BUTTON).and_then(|kind| LIST_KINDS.get(kind.parse::<usize>().ok()?))
                {
                    self.style_markdown(Styling::List(*kind), Some(list_name(*kind, cx)), window, cx);
                } else {
                    let name = ActionTexts::text(&id, None, cx);
                    self.style_plugin(plugin, id, name, window, cx);
                }
            }
        }
    }

    /// The rows of `SetHeaderLevelGroup`, with the renderer of `MyActionButton`'s popup.
    fn heading_levels(&self, cx: &App) -> Vec<ListEntry> {
        let states = self.markdown_states([0, 1, 2, 3, 4, 5, 6].map(Styling::Heading));
        let row = |level: u8| {
            let state = states[usize::from(level)];
            let mut item = ListItem::new(format!("{LEVEL_ROW}{level}"), level_name(level, cx)).toggle(state.on);
            item.set_enabled(state.enabled);
            item.font = Some(font_of_level(level, cx));
            if level > 0 {
                item.secondary = Some(message("markdown.header.level.popup.heading.action.secondary.text", &[&level.to_string()], cx));
                item.secondary_font = Some(font_of_level(0, cx));
            }
            ListEntry::Item(item)
        };
        let group = |levels: std::ops::RangeInclusive<u8>| levels.map(row).collect::<Vec<_>>();
        let groups = [group(0..=0), group(1..=4), group(5..=6)];
        groups.join(&ListEntry::Separator)
    }

    fn show_heading_levels(&mut self, toolbar: &Entity<HintToolbar>, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.heading_levels(cx);
        let (editor, handle) = (cx.weak_entity(), window.window_handle());
        let choose = move |id: SharedString, window: &mut Window, cx: &mut App| {
            let Some(level) = id.strip_prefix(LEVEL_ROW).and_then(|level| level.parse().ok()) else { return };
            let name = level_name(level, cx);
            editor.update(cx, |this, cx| this.style_markdown(Styling::Heading(level), Some(name), window, cx)).ok();
        };
        let (perform, editor) = (choose.clone(), cx.weak_entity());
        let toggles = Toggles::new(
            move |id, cx| _ = handle.update(cx, |_, window, cx| perform(id, window, cx)),
            move |cx| editor.read_with(cx, |this, cx| this.heading_levels(cx)).ok(),
        );
        let menu = cx.new(|cx| {
            let mut menu = ListPopup::new(None, entries, cx).with_style(ListStyle { bordered_icons: true, ..ListStyle::actions() });
            menu.set_toggles(toggles);
            menu
        });
        HintToolbar::show_menu_under_button(toolbar, id, menu, choose, window, cx);
    }

    /// The buttons of `CreateOrChangeListActionGroup`.
    pub(super) fn list_buttons(&self, cx: &App) -> Vec<HintButton> {
        let states = self.markdown_states(LIST_KINDS.map(Styling::List));
        let button = |(index, (kind, state)): (usize, (ListKind, State))| {
            HintButton::new(format!("{LIST_BUTTON}{index}"), list_name(kind, cx))
                .icon(list_icon(kind))
                .enabled(state.enabled)
                .selected(state.on)
        };
        LIST_KINDS.into_iter().zip(states).enumerate().map(button).collect()
    }

    /// `CreateOrChangeListPopupAction.actionPerformed`: a second toolbar, under the first one.
    fn show_kinds_of_lists(&mut self, toolbar: &Entity<HintToolbar>, window: &mut Window, cx: &mut Context<Self>) {
        // The point is the button's height below its top, further down by the button's place in its toolbar.
        let inset = jolt_ui::action_toolbar::insets(cx.theme()).top;
        let corner = toolbar.read(cx).pressed_corner() + point(px(0.), px(inset));
        let editor = cx.weak_entity();
        let press = move |toolbar: &Entity<HintToolbar>, id: SharedString, window: &mut Window, cx: &mut App| {
            editor.update(cx, |this, cx| this.press_plugin_toolbar(toolbar, id, window, cx)).ok();
        };
        let buttons = self.list_buttons(cx);
        let lists = HintToolbar::open(buttons, PLACE, |_| corner, press, window, cx);
        self.set_kinds_of_lists(Some(lists), cx);
    }
}

#[cfg(test)]
mod tests {
    use jolt_util::machine_path::MachinePath;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle};
    use jolt_ui::advanced_settings;
    use jolt_ui::popup_menu::MenuItem;

    use super::*;

    const TEXT: &str = "Some plain text and `code`.\n\n* One\n* Two\n";

    struct Tried {
        window: WindowHandle<Editor>,
        cx: VisualTestContext,
    }

    impl Tried {
        fn new(cx: &mut TestAppContext) -> Self {
            cx.update(|cx| {
                jolt_ui::init("Islands Dark", cx).expect("the theme");
                cx.set_global(ActionGroups(Rc::new(|group, _| {
                    assert_eq!(group, "Markdown.Toolbar.Floating");
                    let item =
                        |id: &str| MenuEntry::Item(MenuItem::new(id.to_owned(), id.rsplit('.').next().unwrap_or_default().to_owned()));
                    let actions = ACTIONS.map(item);
                    [item(HEADING), MenuEntry::Separator].into_iter().chain(actions).chain([MenuEntry::Separator, item(LISTS)]).collect()
                })));
            });
            let crate::document::Opened::Text(document) = crate::document::opened(TEXT.as_bytes(), MachinePath::new("one.md")) else {
                panic!("the text")
            };
            let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
            let mut cx = VisualTestContext::from_window(window.into(), cx);
            window.update(&mut cx, |editor, window, cx| window.focus(&editor.focus_handle(cx), cx)).expect("the window");
            cx.run_until_parked_with_frame();
            Self { window, cx }
        }

        fn with<R>(&mut self, act: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) -> R) -> R {
            let result = self.window.update(&mut self.cx, act).expect("the window");
            self.cx.run_until_parked_with_frame();
            result
        }

        /// Selects with the mouse, clicking so many times where it ends.
        fn select(&mut self, line: usize, columns: Range<usize>, click_count: usize) {
            let [from, to] = [columns.start, columns.end].map(|column| {
                self.with(|editor, _, cx| {
                    let line_height = editor.metrics(cx).line_height_px();
                    let x = editor.text_x(cx) + px(editor.x_of_shown(Position { line, column }, cx) + 1.);
                    editor.painted.get().origin + point(x, line_height * (line as f32 + 0.5))
                })
            });
            let (button, modifiers) = (MouseButton::Left, Modifiers::none());
            self.cx.simulate_event(MouseDownEvent { button, position: from, modifiers, click_count, first_mouse: false });
            self.cx.simulate_mouse_move(to, MouseButton::Left, modifiers);
            self.cx.run_until_parked_with_frame();
            self.cx.simulate_event(gpui::MouseUpEvent { button, position: to, modifiers, click_count });
            self.wait();
        }

        fn wait(&mut self) {
            self.cx.run_until_parked_with_frame();
            self.cx.advance_clock(Duration::from_millis(60));
            self.cx.run_until_parked_with_frame();
        }

        fn press(&mut self, id: &str) {
            self.with(|editor, window, cx| {
                let toolbar = editor.selection_toolbar().expect("the toolbar").clone();
                editor.press_plugin_toolbar(&toolbar, id.to_owned().into(), window, cx);
            });
        }

        /// The buttons that are on, by their texts, once it has been drawn; none while it doesn't show.
        fn on(&mut self) -> Option<Vec<String>> {
            self.with(|editor, _, cx| {
                let toolbar = editor.selection_toolbar()?.read(cx);
                Some(
                    toolbar
                        .buttons()
                        .iter()
                        .filter(|button| button.selected && button.enabled)
                        .map(|button| button.id.to_string())
                        .collect(),
                )
            })
        }

        fn first_line(&mut self) -> String {
            self.with(|editor, _, _| editor.document.contents().lines().next().unwrap_or_default().to_owned())
        }
    }

    #[gpui::test]
    fn toolbar_dispatches_a_component_action_outside_the_shortcut_list(cx: &mut TestAppContext) {
        const ID: &str = "Markdown.Level.2";
        let mut tried = Tried::new(cx);
        tried.with(|_, _, cx| {
            cx.set_global(ActionGroups(Rc::new(|group, _| {
                assert_eq!(group, "Markdown.Toolbar.Floating");
                vec![MenuEntry::Item(MenuItem::new(ID, "Subtitle"))]
            })))
        });
        tried.select(0, 5..10, 1);
        assert_eq!(tried.on(), Some(vec![]));
        tried.press(ID);
        assert_eq!(tried.first_line(), "## Some plain text and `code`.");
        assert_eq!(tried.on(), Some(vec![ID.to_owned()]));
        tried.with(|editor, _, cx| editor.undo(cx));
        assert_eq!(tried.first_line(), TEXT.lines().next().unwrap());
    }

    #[gpui::test]
    fn viewers_disable_component_actions(cx: &mut TestAppContext) {
        let mut tried = Tried::new(cx);
        tried.select(0, 5..10, 1);
        tried.with(|editor, _, cx| {
            editor.set_viewer(true, cx);
            for id in &ACTIONS {
                assert_eq!(editor.markdown_action(id), Some((false, false)));
                editor.change_styling("markdown", id, cx);
            }
            assert_eq!(editor.document.contents(), TEXT);
        });
    }

    #[gpui::test]
    fn the_buttons_follow_what_they_do(cx: &mut TestAppContext) {
        let mut tried = Tried::new(cx);
        tried.select(0, 5..10, 1);
        assert_eq!(tried.on(), Some(vec![HEADING.to_owned()]));
        tried.press(ACTIONS[0]);
        assert_eq!(tried.first_line(), "Some **plain** text and `code`.");
        assert_eq!(tried.on(), Some(vec![HEADING.to_owned(), ACTIONS[0].to_owned()]));
        tried.press(ACTIONS[0]);
        assert_eq!(tried.first_line(), TEXT.lines().next().unwrap());
        assert_eq!(tried.on(), Some(vec![HEADING.to_owned()]));
        // One step each to undo.
        tried.with(|editor, _, cx| editor.undo(cx));
        assert_eq!(tried.first_line(), "Some **plain** text and `code`.");
    }

    #[gpui::test]
    fn code_has_none_and_a_double_click_shows_it(cx: &mut TestAppContext) {
        let mut tried = Tried::new(cx);
        tried.select(0, 21..24, 1);
        assert_eq!(tried.on(), None);
        tried.select(0, 7..7, 2);
        assert!(tried.on().is_some());
        // A second one for the lists, which Escape closes first.
        tried.press(LISTS);
        assert!(tried.with(|editor, _, _| editor.kinds_of_lists().is_some()));
        let escape = jolt_ui::PerformAction { id: "EditorEscape".into() };
        tried.with(|editor, window, cx| editor.perform(&escape, window, cx));
        assert!(tried.with(|editor, _, _| editor.kinds_of_lists().is_none()) && tried.on().is_some());
        tried.with(|editor, window, cx| editor.perform(&escape, window, cx));
        assert_eq!(tried.on(), None);
    }

    #[gpui::test]
    fn a_kind_of_list_leaves_both_toolbars_open(cx: &mut TestAppContext) {
        let mut tried = Tried::new(cx);
        tried.select(2, 2..5, 1);
        tried.press(LISTS);
        tried.press(&format!("{LIST_BUTTON}1"));
        assert_eq!(
            tried.with(|editor, _, _| editor.document.contents().to_string()),
            TEXT.replace("* One", "1. One").replace("* Two", "2. Two")
        );
        let shown = tried.with(|editor, _, cx| {
            let lists = editor.kinds_of_lists().expect("the lists").read(cx);
            lists.buttons().iter().map(|button| button.selected).collect::<Vec<_>>()
        });
        assert_eq!(shown, [false, true, false]);
        assert!(tried.on().is_some_and(|on| on.contains(&LISTS.to_owned())));
    }

    #[gpui::test]
    fn an_advanced_setting_turns_it_off(cx: &mut TestAppContext) {
        let mut tried = Tried::new(cx);
        advanced_settings::load([("markdown.hide.floating.toolbar", "true")]);
        tried.select(0, 5..10, 1);
        assert_eq!(tried.on(), None);
        // The actions work without it.
        assert_eq!(tried.with(|editor, _, _| editor.markdown_action(ACTIONS[1])), Some((true, false)));
        advanced_settings::load([]);
    }
}
