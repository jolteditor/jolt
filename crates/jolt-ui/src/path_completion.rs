// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileChooser/ex/FileTextFieldImpl.java
// - platform/platform-impl/src/com/intellij/openapi/fileChooser/ex/FileTextFieldUtil.java
// - platform/platform-impl/src/com/intellij/openapi/fileChooser/ex/LocalFsFinder.java
// - platform/platform-impl/src/com/intellij/codeInsight/hint/HintUtil.java (the label without suggestions)
// - platform/ide-core/src/com/intellij/openapi/fileChooser/FileChooserDescriptor.java (which files a chooser shows)
// - platform/util/src/com/intellij/openapi/util/io/OSAgnosticPathUtil.java (the user's home)

//! Completion of a path in a text field (`FileTextField`): Code Completion's shortcut lists the folders, and the files if the
//! field takes any, that go on with what is before the caret, and from then on typing does. Enter takes the whole path of the
//! one chosen, Tab puts its name in the place of the one at the caret.

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement, Pixels, Point, Render, SharedString, Styled,
    Subscription, Window, div, point, px, size,
};
use jolt_util::home;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::browse_field::Browse;
use crate::files::{self, Child, Surroundings};
use crate::list_popup::{ListEntry, ListItem, ListPopup, ListPopupEvent, ListStyle, PopupWindow};
use crate::name_matcher::{MatchingMode, build_matcher};
use crate::popup_menu::ActionKeystrokes;
use crate::popup_window::PopupHost;
use crate::text_field::{TextField, TextFieldEvent};
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics};

/// The delay of `myUiUpdater`.
const DELAY: std::time::Duration = std::time::Duration::from_millis(200);
/// `getLocationForCaret`: the popup's distance under the caret.
const CARET_GAP: Pixels = px(2.);
/// IdeBundle `file.chooser.completion.no.suggestions`.
const NO_SUGGESTIONS: &str = "No suggestions";
/// `HintLabel`'s icon and the gap after it.
const HINT_ICON: f32 = 16.;
const HINT_ICON_GAP: f32 = 6.;
const SEPARATOR: char = std::path::MAIN_SEPARATOR;
const IGNORES_CASE: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// What the app knows of files by their names (`FileTypeManager`).
#[derive(Clone, Copy)]
pub struct FileTypes {
    /// The icon of a file, not of a folder. It may read the file.
    pub icon: fn(&MachinePath) -> &'static str,
    /// Whether files and folders of this name show nowhere (`isFileIgnored`).
    pub is_ignored: fn(&str) -> bool,
}

impl gpui::Global for FileTypes {}

impl FileTypes {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or(Self { icon: |_| "fileTypes/text.svg", is_ignored: |_| false })
    }
}

/// `FileChooserDescriptor.isFileVisible`: folders always, as what is chosen may be in them.
fn is_visible(child: &Child, what: Browse, hidden: bool, types: FileTypes) -> bool {
    (child.is_folder || what != Browse::Folder) && !(types.is_ignored)(&child.name.to_string_lossy()) && (hidden || !child.is_hidden)
}

/// `OSAgnosticPathUtil.expandUserHome`: `path` with the user's home for a `~` at its start.
pub fn expand_user_home(path: &str) -> String {
    let home = |rest: &str| std::env::home_dir().map(|home| format!("{}{rest}", home.display()));
    let rest = path.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']));
    rest.and_then(home).unwrap_or_else(|| path.to_owned())
}

/// The folders and files that go on with a path (`CompletionResult`).
#[derive(Clone, Debug, Default, PartialEq)]
struct Suggestions {
    variants: Vec<MachinePathBuf>,
    /// Which of the variants are folders.
    are_folders: Vec<bool>,
    /// The variants' icons.
    icons: Vec<&'static str>,
    preselected: Option<usize>,
    /// The variants are in the folder typed, which has no separator after it (`kidsAfterSeparator`).
    after_separator: Vec<MachinePathBuf>,
}

impl Suggestions {
    /// `getLookupString`.
    fn text(&self, path: &MachinePath) -> String {
        let prefix = if self.after_separator.iter().any(|kid| kid == path) { std::path::MAIN_SEPARATOR_STR } else { "" };
        format!("{prefix}{}", name(path))
    }
}

fn name(path: &MachinePath) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}

/// `LocalFsFinder.normalize`: an absolute path, one that isn't from the user's home.
fn normalize(path: &str, near: &MachinePath) -> MachinePathBuf {
    let home = home::on(&near.machine()).unwrap_or_default();
    match path.strip_prefix('~') {
        Some("") => home,
        Some(rest) if rest.starts_with(SEPARATOR) => home.join(rest.trim_start_matches(SEPARATOR)),
        // Without the separators at its end and doubled ones.
        _ => home.join(near.on_same_machine(path)).tidy(),
    }
}

/// `getClosestParent`.
fn closest_parent(typed: &str, near: &MachinePath, around: &Surroundings) -> Option<MachinePathBuf> {
    let is_there = around.closest == normalize(typed, near).normalized();
    if !typed.is_empty() && is_there && !typed.ends_with(SEPARATOR) {
        return around.closest.parent().map(MachinePath::to_owned);
    }
    Some(around.closest.clone())
}

/// `getMatchingChildren`, and whether each is a folder.
fn matching_children(
    prefix: &str,
    parent: &MachinePath,
    current: &MachinePath,
    around: &Surroundings,
    accepts: &dyn Fn(&Child) -> bool,
) -> Vec<(MachinePathBuf, bool)> {
    let matcher = build_matcher(&format!("*{prefix}"), MatchingMode::IgnoreCase);
    let children = around.children(parent).iter().filter(|child| accepts(child)).map(|child| (parent.join(&child.name), child.is_folder));
    let mut children: Vec<_> = children.filter(|(child, _)| child != current && matcher.matches(&name(child))).collect();
    children.sort_by_cached_key(|(child, _)| if IGNORES_CASE { name(child).to_lowercase() } else { name(child) });
    children
}

/// `processCompletion`, without path variables.
fn suggest(
    typed: &str,
    near: &MachinePath,
    previous: Option<&MachinePath>,
    around: &Surroundings,
    accepts: &dyn Fn(&Child) -> bool,
) -> Suggestions {
    let text = normalize(typed, near).display().to_string();
    let Some(current) = closest_parent(typed, near, around) else { return Suggestions::default() };
    let parent_text = current.display().to_string();
    let same = |a: &str, b: &str| if IGNORES_CASE { a.to_lowercase() == b.to_lowercase() } else { a == b };
    let is_parent = same(&text, &parent_text);
    let closed = typed.ends_with(SEPARATOR) && text.chars().count() > 1;
    if !text.get(..parent_text.len()).is_some_and(|start| start.to_lowercase() == parent_text.to_lowercase()) {
        return Suggestions::default();
    }
    let rest = &text[parent_text.len()..];
    let prefix = match rest.strip_prefix(SEPARATOR) {
        Some(prefix) => prefix,
        None if typed.ends_with(SEPARATOR) => "",
        None => rest,
    };
    let mut variants = matching_children(prefix, &current, &current, around, accepts);
    let after_separator = if is_parent && !closed && !typed.is_empty() { variants.clone() } else { Vec::new() };
    let mut siblings = Vec::new();
    if let Some(grandparent) = current.parent().filter(|_| is_parent && !closed) {
        let start = format!("{}{SEPARATOR}", grandparent.display());
        if text.starts_with(&start) {
            siblings = matching_children(&parent_text[start.len()..], grandparent, &current, around, accepts);
            variants.splice(0..0, siblings.iter().cloned());
        }
    }
    let paths = |found: Vec<(MachinePathBuf, bool)>| found.into_iter().map(|(path, _)| path).collect::<Vec<_>>();
    let after_separator = paths(after_separator);
    let (variants, are_folders): (Vec<_>, Vec<_>) = variants.into_iter().unzip();
    let previous = previous.and_then(|previous| variants.iter().position(|variant| variant == previous));
    let preselected = if is_parent && !siblings.is_empty() {
        None
    } else {
        // The names in upper case are looked at for the prefix as it was typed.
        let upper = || variants.iter().position(|variant| !prefix.is_empty() && name(variant).to_uppercase().starts_with(prefix));
        previous.or_else(upper).or((!variants.is_empty()).then_some(0))
    };
    Suggestions { variants, are_folders, preselected, after_separator, icons: Vec::new() }
}

/// `processChosenFromCompletion`: the text and its caret once `chosen` is taken for what is at `caret`, all of the text or, when
/// `name_only`, the name there.
fn take(text: &str, caret: usize, chosen: &MachinePath, is_folder: bool, name_only: bool) -> (String, usize) {
    let mut path = chosen.display().to_string();
    if is_folder && !path.ends_with(SEPARATOR) {
        path.push(SEPARATOR);
    }
    let whole = |path: String| {
        let caret = path.chars().count();
        (path, caret)
    };
    if !name_only {
        return whole(path);
    }
    let mut chars: Vec<char> = text.chars().collect();
    let is_separator = |chars: &[char], at: usize| chars.get(at) == Some(&SEPARATOR);
    let mut caret = caret.min(chars.len());
    while is_separator(&chars, caret) {
        caret += 1;
    }
    // The name at the caret.
    let Some(start) = (0..caret.max(1)).rev().find(|&at| is_separator(&chars, at)).map(|at| at + 1) else {
        return whole(chosen.display().to_string());
    };
    let end = (start.max(caret)..chars.len()).find(|&at| is_separator(&chars, at)).unwrap_or(chars.len());
    // `replacePathComponent`.
    let name = name(chosen);
    let replaces = if caret >= start {
        let prefix = if caret > start { &chars[start..caret] } else { &chars[start..end] };
        let prefix: String = prefix.iter().collect();
        let starts = if IGNORES_CASE { name.to_uppercase().starts_with(&prefix.to_uppercase()) } else { name.starts_with(prefix.as_str()) };
        starts && !prefix.is_empty()
    } else {
        true
    };
    let (from, to) = if replaces { (start, end) } else { (caret, caret) };
    chars.splice(from..to, name.chars());
    let mut position = from + name.chars().count();
    if is_folder && !is_separator(&chars, position) {
        chars.insert(position, SEPARATOR);
        position += 1;
    }
    if is_separator(&chars, position) {
        position += 1;
    }
    (chars.into_iter().collect(), position)
}

/// What shows under the caret.
enum Shown {
    List { popup: Entity<ListPopup>, _window: PopupWindow },
    Nothing(PopupHost),
}

/// The completion of a text field, which its owner keeps while the field shows.
pub struct PathCompletion {
    field: Entity<TextField>,
    /// What to list, and whether hidden files too.
    what: Browse,
    hidden: bool,
    /// Its machine is that of the paths.
    near: MachinePathBuf,
    shown: Option<Shown>,
    suggestions: Suggestions,
    /// Typing lists the files too (`myAutopopup`).
    automatic: bool,
    /// The latest request (`myUiUpdater`), the only one to be answered.
    request: usize,
    _keys: Subscription,
    _changes: Subscription,
    _blur: Subscription,
}

impl PathCompletion {
    /// Completes paths in `field`, which shows in `window` (`FileChooserFactory.installFileCompletion`), to those that a chooser
    /// of `what` shows, with the `hidden` ones or without. The paths are on the machine of `near`.
    pub fn new(
        field: Entity<TextField>,
        what: Browse,
        hidden: bool,
        near: MachinePathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let changes = cx.subscribe_in(&field, window, |this, _, _: &TextFieldEvent, window, cx| {
            // `processTextChanged`: what shows goes at once.
            if this.automatic {
                this.hide(cx);
                this.request(false, window, cx);
            }
        });
        let focus = field.read(cx).focus_handle(cx);
        let blur = cx.on_blur(&focus, window, |this, _, cx| this.hide(cx));
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if focus.is_focused(window) {
                let taken = this.update(cx, |this, cx| this.key(&event.keystroke, window, cx)).unwrap_or(false);
                if taken {
                    cx.stop_propagation();
                }
            }
        });
        cx.on_release(|this, cx| this.close_shown(cx)).detach();
        Self {
            field,
            what,
            hidden,
            near,
            shown: None,
            suggestions: Suggestions::default(),
            automatic: false,
            request: 0,
            _keys: keys,
            _changes: changes,
            _blur: blur,
        }
    }

    /// Whether the list of files shows (`isPopupDisplayed`).
    pub fn is_open(&self) -> bool {
        matches!(self.shown, Some(Shown::List { .. }))
    }

    fn close_shown(&mut self, cx: &mut App) {
        match self.shown.take() {
            Some(Shown::List { popup, .. }) => popup.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed)),
            Some(Shown::Nothing(host)) => host.close(cx),
            None => {}
        }
    }

    /// `hideCurrentPopup`.
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.request += 1;
        self.close_shown(cx);
    }

    /// `processListSelection`: whether the completion took the key.
    fn key(&mut self, key: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // `IdeActions.ACTION_CODE_COMPLETION`.
        if ActionKeystrokes::matches("CodeCompletion", key, cx) {
            self.request(true, window, cx);
            return true;
        }
        let Some(shown) = &self.shown else { return false };
        let Shown::List { popup, .. } = shown else {
            // `setCancelKeyEnabled` is on for the label.
            let is_escape = key.key == "escape";
            self.close_shown(cx);
            return is_escape;
        };
        let popup = popup.clone();
        let is_plain = !key.modifiers.modified();
        match key.key.as_str() {
            "escape" => {
                self.automatic = false;
                self.hide(cx);
                self.collapse_selection(cx);
            }
            "up" | "down" | "pageup" | "pagedown" if is_plain => _ = popup.update(cx, |popup, cx| popup.key(key, window, cx)),
            "enter" | "tab" if is_plain => {
                let selected = popup.read(cx).selected_id().and_then(|id| id.parse::<usize>().ok());
                let Some(index) = selected else { return false };
                self.hide(cx);
                self.choose(index, key.key == "tab", cx);
            }
            _ => return false,
        }
        true
    }

    /// The popup's cancel callback: the tail of the path isn't selected any more.
    fn collapse_selection(&self, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| {
            let caret = field.caret();
            field.select_range(caret, caret, cx);
        });
    }

    fn choose(&mut self, index: usize, name_only: bool, cx: &mut Context<Self>) {
        let Some(chosen) = self.suggestions.variants.get(index).cloned() else { return };
        let is_folder = self.suggestions.are_folders[index];
        self.field.update(cx, |field, cx| {
            let (text, caret) = take(field.text(), field.caret(), &chosen, is_folder, name_only);
            field.set_text(&text, cx);
            field.select_range(caret, caret, cx);
        });
    }

    /// `getCompletionBase`: the text before the caret.
    fn base(&self, cx: &App) -> String {
        let field = self.field.read(cx);
        field.text().chars().take(field.caret()).collect()
    }

    /// `suggestCompletion`: lists the files soon, unless the path is changed by then; `explicit` is a shortcut's.
    fn request(&mut self, explicit: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.automatic |= explicit;
        self.request += 1;
        let (request, what, hidden, types) = (self.request, self.what, self.hidden, FileTypes::get(cx));
        let (files, near) = (files::get(cx), self.near.clone());
        let selected = match &self.shown {
            Some(Shown::List { popup, .. }) => popup.read(cx).selected_id().and_then(|id| id.parse::<usize>().ok()),
            _ => None,
        };
        let previous = selected.and_then(|index| self.suggestions.variants.get(index).cloned());
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            let Ok(Some(base)) = this.read_with(cx, |this, cx| (this.request == request).then(|| this.base(cx))) else { return };
            let path = normalize(&base, &near).normalized();
            let around = files.around(path.clone()).await;
            // A complete path already (IDEA-78996).
            if around.closest == path && !around.is_folder {
                return;
            }
            let found = cx.background_spawn(async move {
                let suggestions = suggest(&base, &near, previous.as_deref(), &around, &|child| is_visible(child, what, hidden, types));
                (suggestions, base)
            });
            let (mut suggestions, base) = found.await;
            // `LookupFile.getIcon`.
            let icon =
                |(path, is_folder): (&MachinePathBuf, &bool)| if *is_folder { crate::icons::nodes::FOLDER } else { (types.icon)(path) };
            suggestions.icons = suggestions.variants.iter().zip(&suggestions.are_folders).map(icon).collect();
            this.update_in(cx, |this, window, cx| {
                if this.request == request && this.field.read(cx).is_focused(window) {
                    this.show(suggestions, &base, explicit, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// `showCompletionPopup`.
    fn show(&mut self, suggestions: Suggestions, base: &str, explicit: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.close_shown(cx);
        // `selectCompletionRemoveText`: what follows the caret is what goes.
        let caret = base.chars().count();
        let end = self.field.read(cx).text().chars().count();
        if explicit && !suggestions.variants.is_empty() {
            self.field.update(cx, |field, cx| field.select_range(end, caret, cx));
        }
        self.suggestions = suggestions;
        // The field has been drawn since it changed: the request waited for longer.
        self.open(caret < end, explicit, window, cx);
    }

    fn open(&mut self, has_tail: bool, explicit: bool, window: &mut Window, cx: &mut Context<Self>) {
        // `getLocationForCaret`.
        let Some(caret) = self.field.read(cx).caret_bounds(window, cx) else { return };
        let origin = window.bounds().origin + caret.bottom_right() + point(px(0.), CARET_GAP);
        if self.suggestions.variants.is_empty() {
            if explicit {
                self.show_nothing(origin, window, cx);
            }
            return;
        }
        let mut entries = Vec::new();
        for (index, path) in self.suggestions.variants.iter().enumerate() {
            // `getSeparatorAboveOf`: the folder typed above what is in it, below those beside it.
            if index > 0 && self.suggestions.after_separator.first() == Some(path) {
                entries.push(ListEntry::Header(path.parent().map(name).unwrap_or_default().into()));
            }
            let mut item = ListItem::new(index.to_string(), self.suggestions.text(path));
            item.icon = self.suggestions.icons.get(index).map(|icon| (*icon).into());
            entries.push(ListEntry::Item(item));
        }
        let style = ListStyle {
            // `JBList`'s.
            background: Some(crate::current_theme::list::background(cx.theme())),
            chooser: true,
            grouped_renderer: true,
            ..Default::default()
        };
        let preselected = self.suggestions.preselected;
        let popup = cx.new(|cx| {
            let mut popup = ListPopup::new(None, entries, cx).with_style(style);
            if has_tail {
                // IdeBundle `file.chooser.completion.ad.text`, with `EditorChooseLookupItemReplace`'s shortcut.
                popup = popup
                    .with_ad_text(format!("Use {} to keep tail of the path", if cfg!(target_os = "macos") { "\u{21e5}" } else { "Tab" }));
            }
            match preselected {
                Some(index) => popup.select_initially(&index.to_string(), cx),
                None => popup.select_nothing(),
            }
            popup
        });
        let this = cx.weak_entity();
        let on_close = move |chosen: Option<SharedString>, cx: &mut App| {
            cx.defer(move |cx| {
                this.update(cx, |this, cx| {
                    if let Some(index) = chosen.and_then(|id| id.parse().ok()) {
                        this.shown = None;
                        this.choose(index, false, cx);
                    }
                })
                .ok();
            });
        };
        let shown = PopupWindow::open_unfocused(popup.clone(), origin, window, on_close, cx);
        self.shown = Some(Shown::List { popup, _window: shown });
    }

    /// `showNoSuggestions`: an error's label in a popup of its own.
    fn show_nothing(&mut self, origin: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let text = f32::from(java_string_width(NO_SUGGESTIONS, &font, theme.ui_font_size, window)).ceil();
        let content = size(HINT_ICON + HINT_ICON_GAP + text, metrics.height as f32);
        let origin = crate::popup_window::fitted(origin, content, window, cx);
        let bounds = gpui::Bounds::new(origin, content.map(px));
        let label = cx.new(|_| NoSuggestions);
        self.shown = Some(Shown::Nothing(PopupHost::open(label, bounds, Some(window.window_handle()), cx)));
    }
}

/// `HintUtil.createErrorLabel`.
struct NoSuggestions;

impl Render for NoSuggestions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        div()
            .size_full()
            .relative()
            // `HintUtil.getErrorColor`.
            .bg(theme.color_or("Editor.ToolTip.errorBackground", 0x56272B))
            .child(div().absolute().left_0().top_0().child(crate::icon("expui/status/error.svg")))
            .child(
                div()
                    .absolute()
                    .left(px(HINT_ICON + HINT_ICON_GAP))
                    .top(metrics.top_for_baseline(metrics.ascent))
                    .line_height(metrics.line_height())
                    .font(crate::fonts::ui_font(&theme.ui_font_family))
                    .text_size(theme.ui_font_size)
                    .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                    .whitespace_nowrap()
                    .child(NO_SUGGESTIONS),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders(names: &[&str]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for name in names {
            std::fs::create_dir_all(root.path().join(name)).unwrap();
        }
        root
    }

    /// A path as the system writes it.
    fn native(path: String) -> String {
        path.replace('/', std::path::MAIN_SEPARATOR_STR)
    }

    fn listed(typed: &str) -> (Vec<String>, Option<usize>) {
        let around = Surroundings::of(normalize(typed, MachinePath::new("")).normalized().as_local().unwrap());
        let found = suggest(typed, MachinePath::new(""), None, &around, &|child| child.is_folder);
        (found.variants.iter().map(|path| found.text(path)).collect(), found.preselected)
    }

    #[test]
    fn folders_go_on_with_the_path() {
        let root = folders(&["source/main", "source/test", "Sound", "docs"]);
        std::fs::write(root.path().join("sources.txt"), "").unwrap();
        let root = dunce::canonicalize(root.path()).unwrap();
        let typed = |rest: &str| listed(&native(format!("{}/{rest}", root.display())));
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let all = if IGNORES_CASE { ["docs", "Sound", "source"] } else { ["Sound", "docs", "source"] };
        assert_eq!(typed(""), (names(&all), Some(0)));
        assert_eq!(typed("so"), (names(&["Sound", "source"]), Some(0)));
        // Anywhere in the name, as `*` starts the pattern.
        assert_eq!(typed("oc"), (names(&["docs"]), Some(0)));
        // A folder without a separator after it is itself one to choose.
        assert_eq!(typed("source"), (names(&["source"]), Some(0)));
        assert_eq!(typed("source/"), (names(&["main", "test"]), Some(0)));
        assert_eq!(typed("nothing/there"), (Vec::new(), None));
    }

    #[test]
    fn choosers_show_what_can_be_chosen() {
        let root = folders(&["build", ".cache", "skipped"]);
        for file in ["build.sh", ".profile"] {
            std::fs::write(root.path().join(file), "").unwrap();
        }
        let types = FileTypes { icon: |_| "", is_ignored: |name| name == "skipped" };
        let shown = |what, hidden| {
            let names = ["build", ".cache", "skipped", "build.sh", ".profile", "missing"];
            let around = Surroundings::of(root.path());
            let is_shown = |child: &Child| is_visible(child, what, hidden, types);
            let shown = |name: &&str| {
                around.children(MachinePath::new(root.path())).iter().any(|child| child.name == MachinePath::new(name) && is_shown(child))
            };
            names.into_iter().filter(shown).collect::<Vec<_>>()
        };
        assert_eq!(shown(Browse::Folder, true), ["build", ".cache"]);
        assert_eq!(shown(Browse::File, true), ["build", ".cache", "build.sh", ".profile"]);
        assert_eq!(shown(Browse::Any, true), shown(Browse::File, true));
        #[cfg(unix)]
        assert_eq!(shown(Browse::File, false), ["build", "build.sh"]);
    }

    #[test]
    fn a_tilde_is_the_users_home() {
        let home = std::env::home_dir().unwrap().display().to_string();
        assert_eq!(expand_user_home("~"), home);
        assert_eq!(expand_user_home("~/bin/git"), format!("{home}/bin/git"));
        assert_eq!(["~else/bin", "/~/bin", ""].map(expand_user_home), ["~else/bin", "/~/bin", ""]);
    }

    #[test]
    fn tab_keeps_the_tail_of_the_path() {
        let root = folders(&["source/main", "second"]);
        let root = dunce::canonicalize(root.path()).unwrap();
        let base = root.display().to_string();
        let start = base.chars().count() + 1;
        let second = root.join("second");
        let text = native(format!("{base}/sec/main"));
        assert_eq!(take(&text, start + 2, MachinePath::new(&second), true, true), (native(format!("{base}/second/main")), start + 7));
        // Right before a separator, the name after it is the one looked at.
        assert_eq!(take(&text, start + 3, MachinePath::new(&second), true, true), (native(format!("{base}/sec/second/main")), start + 11));
        assert_eq!(take(&text, start + 2, MachinePath::new(&second), true, false), (native(format!("{base}/second/")), start + 7));
        // A name that doesn't go on with what is before the caret joins it.
        assert_eq!(
            take(&native(format!("{base}/x")), start + 1, MachinePath::new(&second), true, true),
            (native(format!("{base}/xsecond/")), start + 8)
        );
        assert_eq!(take("x", 1, MachinePath::new(&second), false, true).0, second.display().to_string());
    }
}
