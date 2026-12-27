// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/searchEverywhere/frontend/src/tabs/actions/SeActionItemPresentationRenderer.kt
// - platform/searchEverywhere/frontend/src/tabs/files/SeTargetItemPresentationRenderer.kt
// - platform/searchEverywhere/frontend/src/tabs/text/SeTextSearchItemPresentationRenderer.kt
// - platform/lang-impl/src/com/intellij/find/impl/TextSearchListAgnosticRenderer.java
// - platform/lang-impl/src/com/intellij/find/impl/FileAndLineTextRenderer.java

//! How Search Everywhere's list draws its rows.

use std::path::Path;
use std::rc::Rc;

use gpui::{App, FontWeight, IntoElement as _, ParentElement as _, SharedString, Styled as _, Window, div, px};
use jolt_ui::colored_text::{ColoredCell, Fragment, ICON_SIZE, TEXT_BORDER};
use jolt_ui::icons::nodes;
use jolt_ui::on_off_button::{self, OnOffButton};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::tree::CellPainter;
use jolt_ui::{ActiveTheme, FontMetrics};

use super::actions::ActionItem;
use super::files::FileItem;
use super::symbols::{self, SymbolItem};
use crate::find_files::Hit;

/// `LcrRow`'s gap between its cells (`DEFAULT_GAP`).
const LCR_GAP: f32 = 6.;
/// `UIUtil.getListCellHPadding`: a `ColoredListCellRenderer`'s ipad.
const LIST_CELL_PADDING: f32 = 7.;
/// `cutName`: a shorter name is never cut.
const CUT_NAME_LENGTH: usize = 40;

/// A result (`SeResultListItemRow`).
#[derive(Clone)]
pub(super) enum Row {
    File(FileItem),
    Symbol(SymbolItem),
    Action(ActionItem),
    Text(Hit),
}

impl Row {
    /// How well it matches, compared across the providers; text has no weight.
    pub fn weight(&self) -> i32 {
        match self {
            Self::File(file) => file.weight,
            Self::Symbol(symbol) => symbol.weight,
            Self::Action(action) => action.weight,
            Self::Text(_) => 0,
        }
    }

    /// Its place among the rows, the first the least: by weight, then by provider
    /// (`SePlatformProviderPriorities`), text after all others.
    pub fn order(&self) -> (bool, std::cmp::Reverse<i32>, u8) {
        let provider = match self {
            Self::Symbol(symbol) if symbol.class => 0,
            Self::File(_) => 1,
            Self::Symbol(_) => 2,
            Self::Action(_) => 3,
            Self::Text(_) => 4,
        };
        (matches!(self, Self::Text(_)), std::cmp::Reverse(self.weight()), provider)
    }
}

/// `Popup.Selection.leftRightInset` with `Popup.Selection.innerInsets`: where a row's content
/// starts and ends.
pub(super) fn content_inset(cx: &App) -> f32 {
    let theme = cx.theme();
    let inner = theme.insets("Popup.Selection.innerInsets", jolt_ui::Insets::new(0, 8, 0, 8));
    theme.int("Popup.Selection.leftRightInset", 8) as f32 + f32::from(inner.left)
}

/// What a row shows at a place: from the left, or up to the right end.
enum Part {
    Icon(SharedString, bool),
    Text(Fragment, Vec<std::ops::Range<usize>>),
    /// `LcrSwitchImpl`: whether it is on.
    Switch(bool),
}

/// A row's painter, and the width that it would like (`getPreferredSize`).
pub(super) struct Cell {
    pub painter: CellPainter,
    pub width: f32,
}

/// `listCellRenderer`'s row (`LcrRow`): its cells one after the other `LCR_GAP` apart from the
/// left, and those aligned right at the end. In a row too narrow for them the first of those gives
/// way, down to nothing (`ColumnsSizeCalculator.calculateResizedWidths`: only a cell with an
/// alignment is resizable); the others keep their width, and what sticks out of the row is cut.
fn lcr_row(left: Vec<Part>, mut right: Vec<Part>, window: &Window, cx: &App) -> Cell {
    let theme = cx.theme();
    let row_height = f32::from(jolt_ui::current_theme::list::row_height(theme));
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    let icon_y = ((row_height - ICON_SIZE) / 2.).floor();
    // `LcrTextImpl`: a colored component without ipad (its text border around the font's height),
    // centered in the row rounding down the room above.
    let cell_height = metrics.height as f32 + 2. * TEXT_BORDER;
    let cell_top = ((row_height - cell_height + 1.) / 2.).floor();
    // Each part with where it starts and its width.
    let lay_out = |parts: Vec<Part>| {
        let mut x = 0.;
        let mut placed = Vec::new();
        for part in parts {
            let width = match &part {
                Part::Icon(..) => ICON_SIZE,
                Part::Switch(_) => on_off_button::WIDTH,
                Part::Text(fragment, _) => jolt_ui::colored_text::fragments_width(std::slice::from_ref(fragment), window, cx).ceil(),
            };
            placed.push((part, x, width));
            x += width + LCR_GAP;
        }
        (placed, (x - LCR_GAP).max(0.))
    };
    let inset = content_inset(cx);
    let last = right.split_off(right.len().min(1));
    let [(left, left_width), (right, right_width), (last, last_width)] = [left, right, last].map(lay_out);
    let gap = |after: &Vec<_>, before: &Vec<_>| if after.is_empty() || before.is_empty() { 0. } else { LCR_GAP };
    let (right_gap, last_gap) = (gap(&left, &right), gap(&right, &last));
    let width = 2. * inset + left_width + right_gap + right_width + last_gap + last_width;
    let draw = move |parts: &[(Part, f32, f32)]| -> Vec<gpui::AnyElement> {
        let draw = |(part, x, width): &(Part, f32, f32)| match part {
            Part::Icon(path, disabled) => {
                div().absolute().left(px(*x)).top(px(icon_y)).child(jolt_ui::icon(path.clone()).disabled(*disabled)).into_any_element()
            }
            Part::Switch(on) => div()
                .absolute()
                .left(px(*x))
                .top(px(((row_height - on_off_button::HEIGHT) / 2.).floor()))
                .child(OnOffButton::shown(*on))
                .into_any_element(),
            Part::Text(fragment, matches) => div()
                .absolute()
                .left(px(x - TEXT_BORDER))
                .top(px(cell_top))
                .w(px(width + 2. * TEXT_BORDER))
                .h(px(cell_height))
                .child(ColoredCell::new(cell_height).ipad(0., 0.).append(fragment.clone()).highlight_matches(1, matches))
                .into_any_element(),
        };
        parts.iter().filter(|(part, ..)| !matches!(part, Part::Icon(path, _) if path.is_empty())).map(draw).collect()
    };
    let painter: CellPainter = Rc::new(move |_, _| {
        div()
            .size_full()
            .pl(px(inset - TEXT_BORDER))
            .pr(px(inset))
            .child(
                // With the first text's border, which lies outside the row's content (`visualPaddings`).
                div()
                    .size_full()
                    .pl(px(TEXT_BORDER))
                    .flex()
                    .overflow_hidden()
                    .child(div().relative().flex_none().w(px(left_width)).h_full().children(draw(&left)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .pl(px(right_gap))
                            .flex()
                            .justify_end()
                            .overflow_hidden()
                            .child(div().relative().w(px(right_width)).min_w_0().h_full().overflow_hidden().children(draw(&right))),
                    )
                    .child(div().relative().flex_none().ml(px(last_gap)).w(px(last_width)).h_full().children(draw(&last))),
            )
            .into_any_element()
    });
    Cell { painter, width }
}

/// `StringUtil.indexOfIgnoreCase`: the byte range of the first `pattern` in `text`.
fn find_ignore_case(text: &str, pattern: &str) -> Option<std::ops::Range<usize>> {
    let alike = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    text.char_indices().find_map(|(start, _)| {
        let mut rest = text[start..].char_indices();
        for wanted in pattern.chars() {
            rest.next().filter(|(_, c)| alike(*c, wanted))?;
        }
        Some(start..start + rest.next().map_or(text.len() - start, |(end, _)| end))
    })
}

/// A row in a list `width` wide.
pub(super) fn cell(row: &Row, selected: bool, query: &str, root: &Path, width: f32, window: &Window, cx: &App) -> Cell {
    match row {
        Row::File(file) => file_row(file, selected, root, width, window, cx),
        Row::Symbol(symbol) => symbol_row(symbol, selected, width, window, cx),
        Row::Action(action) => action_row(action, selected, query, width, window, cx),
        Row::Text(hit) => text_row(hit, selected, window, cx),
    }
}

fn colors(selected: bool, cx: &App) -> (gpui::Hsla, gpui::Hsla) {
    let theme = cx.theme();
    // `NamedColorUtil.getInactiveTextColor`.
    let gray = theme.color_or("Component.infoForeground", 0x868A91);
    if selected {
        (theme.color_or("List.selectionForeground", 0xD1D3D9), gray)
    } else {
        (theme.color_or("List.foreground", 0xD1D3D9), gray)
    }
}

/// `SeTargetItemPresentation`.
struct Target {
    icon: &'static str,
    name: Fragment,
    matches: Vec<std::ops::Range<usize>>,
    container: String,
    location: Option<String>,
    location_icon: Option<&'static str>,
}

/// `SeTargetItemPresentationRenderer`: the icon, the name with the matches while selected, what it is in
/// in grey, and its location with an icon at the right.
fn target_row(target: Target, selected: bool, width: f32, window: &Window, cx: &App) -> Cell {
    let theme = cx.theme();
    let (foreground, gray) = colors(selected, cx);
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let text_width = |text: &str| f32::from(java_string_width(text, &font, theme.ui_font_size, window));
    let name_width = text_width(&target.name.text);
    let location_width = target.location.as_deref().map_or(0., &text_width);
    // `maxContainerTextWidth`.
    let room = width - name_width - 16. - location_width - 20.;
    let container = super::shortener::shorten_container_text(&target.container, room, &text_width);
    let icons = if target.location_icon.is_some() { 2. } else { 1. };
    let content = 2. * LCR_GAP + 2. * content_inset(cx) + icons * ICON_SIZE + name_width + text_width(&container);
    let matches = if selected { target.matches } else { Vec::new() };
    let mut left = vec![Part::Icon(target.icon.into(), false), Part::Text(target.name, matches)];
    if !container.is_empty() {
        left.push(Part::Text(Fragment::new(container, gray), Vec::new()));
    }
    let mut right = Vec::new();
    if let Some(location) = target.location {
        right.push(Part::Text(Fragment::new(location, if selected { foreground } else { gray }), Vec::new()));
        // Without room for it the icon would lie over the text.
        if let Some(icon) = target.location_icon.filter(|_| content < width) {
            right.push(Part::Icon(icon.into(), false));
        }
    }
    lcr_row(left, right, window, cx)
}

/// A symbol with what it is in, as classes have it in IntelliJ, and its file at the right
/// (`LspWorkspaceSymbolNavigationItem.getPresentation`, which leaves out what it is in).
fn symbol_row(item: &SymbolItem, selected: bool, width: f32, window: &Window, cx: &App) -> Cell {
    let symbol = &item.symbol;
    let target = Target {
        icon: symbols::icon(symbol.kind),
        name: Fragment::new(symbol.name.clone(), colors(selected, cx).0).strikeout(symbol.deprecated),
        matches: item.fragments.clone(),
        container: symbol.container.clone().unwrap_or_default(),
        location: symbol.path.file_name().map(|name| name.to_string_lossy().into_owned()),
        location_icon: None,
    };
    target_row(target, selected, width, window, cx)
}

/// A file with its folder, and its project at the right.
fn file_row(file: &FileItem, selected: bool, root: &Path, width: f32, window: &Window, cx: &App) -> Cell {
    let theme = cx.theme();
    let project = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    // `SymbolPresentationUtil.getFilePathPresentation`: a folder shows its own path.
    let shown = if file.folder { Some(file.path.as_path()) } else { file.path.parent() };
    let (container, location) = match shown.map(|folder| (folder.strip_prefix(root), folder)) {
        Some((Ok(_), folder)) if file.folder && folder == root => (user_home_relative(folder), Some(project)),
        Some((Ok(folder), _)) if folder.as_os_str().is_empty() => (".".to_owned(), Some(project)),
        Some((Ok(folder), _)) => (folder.display().to_string(), Some(project)),
        Some((Err(_), parent)) => (user_home_relative(parent), None),
        None => (String::new(), None),
    };
    let icon = match file.folder {
        false => crate::file_type::patched_icon(&file.path, crate::project_view::file_icon(&file.name)),
        true if file.path == root => nodes::MODULE,
        true => nodes::FOLDER,
    };
    // `presentableTextFgColor`, the file status's; a selected row's text keeps the list's.
    let name_color = match crate::commit_view::FileStatuses::of(&file.path, cx) {
        Some(status) if !selected && !file.folder => crate::commit_view::status_color(status, theme),
        _ => colors(selected, cx).0,
    };
    let target = Target {
        icon,
        name: Fragment::new(file.name.clone(), name_color),
        matches: file.fragments.clone(),
        container,
        location_icon: location.as_ref().map(|_| "expui/nodes/module.svg"),
        location,
    };
    target_row(target, selected, width, window, cx)
}

/// `SeActionItemPresentationRenderer`: the action's icon or its room, its name with the pattern
/// marked while selected, its shortcut small and bold after it, and its menu path at the right. A
/// toggle has its menu path before its name, and a switch at the right.
fn action_row(action: &ActionItem, selected: bool, query: &str, width: f32, window: &Window, cx: &App) -> Cell {
    let theme = cx.theme();
    let (foreground, gray) = colors(selected, cx);
    let disabled = !selected && !action.enabled;
    // `defaultActionForeground`, and the shortcut's `groupForeground`.
    let name_color = if disabled { gray } else { foreground };
    let group_color = if selected {
        foreground
    } else if disabled {
        theme.color_or("Label.disabledForeground", 0x6F737A)
    } else {
        gray
    };
    // `getName`.
    let full_name = match &action.location {
        Some(location) if action.switch.is_some() && action.text.is_empty() => location.to_string(),
        Some(location) if action.switch.is_some() => format!("{location}: {}", action.text),
        _ => action.text.clone(),
    };
    let name = cut_name(&full_name, action.shortcut.as_deref(), width, window, cx);
    let matches = if selected { find_ignore_case(&name, query).into_iter().collect() } else { Vec::new() };
    let mut left = Vec::new();
    if jolt_ui::UiSettings::get(cx).icons_in_menus {
        left.push(Part::Icon(action.icon.clone().unwrap_or_default(), disabled));
    }
    left.push(Part::Text(Fragment::new(name, name_color), matches));
    if let Some(shortcut) = &action.shortcut {
        left.push(Part::Text(Fragment::bold(shortcut.clone(), group_color).smaller(), Vec::new()));
    }
    let right = match action.switch {
        Some(on) => Some(Part::Switch(on)),
        None => action
            .location
            .clone()
            .map(|location| Part::Text(Fragment::new(location, if selected { foreground } else { gray }), Vec::new())),
    };
    lcr_row(left, right.into_iter().collect(), window, cx)
}

/// `cutName`: a long name cut to the list's width less the shortcut's.
fn cut_name(name: &str, shortcut: Option<&str>, width: f32, window: &Window, cx: &App) -> String {
    if name.chars().count() < CUT_NAME_LENGTH {
        return name.to_owned();
    }
    let theme = cx.theme();
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let measure = |text: &str, font: &gpui::Font| f32::from(java_string_width(text, font, theme.ui_font_size, window));
    let bold = gpui::Font { weight: FontWeight::SEMIBOLD, ..font.clone() };
    let free = width - shortcut.map_or(0., |shortcut| measure(&format!(" {shortcut}"), &bold));
    let full = measure(name, &font);
    if free <= 0. || full <= free {
        return name.to_owned();
    }
    let count = name.chars().count();
    let mut kept = (((free - measure("...", &font)) / full * count as f32) as usize).max(1);
    loop {
        let cut: String = name.chars().take(kept).collect();
        if kept == 1 || measure(&format!("{cut}..."), &font) <= free {
            return format!("{}...", cut.trim());
        }
        kept -= 1;
    }
}

/// `SeTextSearchItemPresentationRenderer`: the usage's text after its icon, its matches marked
/// while selected, then the file and line at the right.
fn text_row(hit: &Hit, selected: bool, window: &Window, cx: &App) -> Cell {
    let height = f32::from(jolt_ui::current_theme::list::row_height(cx.theme()));
    let (foreground, gray) = colors(selected, cx);
    // `ColoredListCellRenderer.append`.
    let chunks = crate::usage_view::snippet::fragments(&hit.snippet, selected.then_some(foreground), cx)
        .map(|(fragment, matched)| fragment.search_match(selected && matched));
    let usage = ColoredCell::new(height).ipad(0., LIST_CELL_PADDING).icon("expui/nodes/textArea.svg").append_all(chunks);
    let ordinal = if selected { foreground } else { gray };
    let file = ColoredCell::new(height)
        .ipad(LIST_CELL_PADDING, LIST_CELL_PADDING)
        .append_all([Fragment::new(hit.name.to_string(), ordinal), Fragment::new(format!(" {}", hit.line + 1), ordinal)]);
    let file_width = file.preferred_width(window, cx);
    let inset = content_inset(cx);
    let width = 2. * inset + usage.preferred_width(window, cx) + file_width;
    let painter: CellPainter = Rc::new(move |_, _| {
        div()
            .size_full()
            .flex()
            .px(px(inset))
            .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(usage.clone()))
            .child(div().flex_none().w(px(file_width)).h_full().child(file.clone()))
            .into_any_element()
    });
    Cell { painter, width }
}

/// `FileUtil.getLocationRelativeToUserHome`.
pub(crate) fn user_home_relative(path: &Path) -> String {
    match std::env::home_dir().as_deref().and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if !rest.as_os_str().is_empty() => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        _ => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_pattern_in_any_case() {
        assert_eq!(find_ignore_case("Show Split", "split"), Some(5..10));
        assert_eq!(find_ignore_case("\u{c9}t\u{e9} log", "\u{e9}T\u{c9}"), Some(0..5));
        assert_eq!(find_ignore_case("Show", "shows"), None);
    }
}
