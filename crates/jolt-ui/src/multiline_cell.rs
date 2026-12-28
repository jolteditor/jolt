// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ui/MultilineTreeCellRenderer.java.

//! Cells of a tree with an icon, a text before the others, such as a message's place in a file, and texts that go on in further
//! lines where the view is too narrow for them. The rows are as high as their lines need.

use gpui::{AnyElement, App, Context, FontWeight, IntoElement, ParentElement, Pixels, SharedString, Styled, Window, div, px, size};

use crate::current_theme::tree;
use crate::text_metrics::{FontMetrics, integer_string_width};
use crate::theme::ActiveTheme;
use crate::tree::{CellState, Tree, TreeId};

/// `myLabelInsets`.
const LABEL_INSET_X: f32 = 2.;
const LABEL_INSET_Y: f32 = 1.;
/// `MIN_WIDTH`: in less room there is no text.
const MIN_WIDTH: f32 = 10.;
/// Between the icon and the texts, and between the prefix and the lines (`getTreeCellRendererComponent`).
const ICON_GAP: f32 = 2.;
const PREFIX_GAP: f32 = 5.;
/// The size of a node's icon.
const ICON_SIZE: f32 = 16.;

/// What a cell shows.
#[derive(Clone, Debug, Default)]
pub struct MultilineCell {
    pub icon: Option<SharedString>,
    /// Shown once, before the first line; the lines start after it.
    pub prefix: SharedString,
    pub lines: Vec<SharedString>,
    /// As a file's name above its messages (`GroupingElement.isRenderWithBoldFont`).
    pub bold: bool,
    /// `isIconVerticallyCentered`: the icon in the middle of the lines, not beside the first one.
    pub icon_in_middle: bool,
}

/// Makes `cell` give what the rows of a tree show (`MultilineTreeCellRenderer.installRenderer`).
pub fn install<T: TreeId>(tree: &mut Tree<T>, cell: impl Fn(&T, &App) -> MultilineCell + 'static, cx: &mut Context<Tree<T>>) {
    let cell = std::rc::Rc::new(cell);
    tree.set_renderer_size({
        let cell = cell.clone();
        move |row, available, window, cx| cell(&row.id, cx).size(available, window, cx)
    });
    let renderer = move |row: &crate::tree::TreeRow<T>, state: CellState, _: &mut Window, cx: &mut App| {
        let cell = cell(&row.id, cx);
        let shown =
            move |room: gpui::Size<Pixels>, window: &mut Window, cx: &mut App| cell.render(f32::from(room.width), &state, window, cx);
        crate::tree::paint_once(crate::size_aware(shown).into_any_element())
    };
    tree.set_renderer(renderer, cx);
}

/// A cell's measures, in whole pixels.
struct Measures {
    font: gpui::Font,
    font_size: Pixels,
    metrics: FontMetrics,
    prefix_width: f32,
    /// `myTextInsets.left`.
    text_x: f32,
}

impl Measures {
    fn width(&self, text: &str, window: &Window) -> f32 {
        f32::from(integer_string_width(text, &self.font, self.font_size, window))
    }
}

impl MultilineCell {
    fn measures(&self, window: &Window, cx: &App) -> Measures {
        let theme = cx.theme();
        let weight = if self.bold { FontWeight::BOLD } else { FontWeight::NORMAL };
        let font = gpui::Font { weight, ..crate::fonts::ui_font(&theme.ui_font_family) };
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, weight, cx);
        let mut measures = Measures { font, font_size: theme.ui_font_size, metrics, prefix_width: 0., text_x: LABEL_INSET_X };
        if self.icon.is_some() {
            measures.text_x += ICON_SIZE + ICON_GAP;
        }
        if !self.prefix.is_empty() {
            measures.prefix_width = measures.width(&self.prefix, window) + PREFIX_GAP;
            measures.text_x += measures.prefix_width;
        }
        measures
    }

    /// The lines in a cell `width` wide (`calculateWraps`), none if it is too narrow for any.
    fn wrapped(&self, width: f32, measures: &Measures, window: &Window) -> Option<Vec<String>> {
        if width < MIN_WIDTH {
            return None;
        }
        let printable = width - measures.text_x - LABEL_INSET_X;
        Some(self.lines.iter().flat_map(|line| wrap(line, printable, |text| measures.width(text, window))).collect())
    }

    /// `getPreferredSize` where `available` is the width there is.
    fn size(&self, available: f32, window: &Window, cx: &App) -> gpui::Size<f32> {
        let measures = self.measures(window, cx);
        let wrapped = self.wrapped(available, &measures, window);
        // `recalculateWraps`: too narrow a cell has a line for each character.
        let count = wrapped.as_ref().map_or_else(|| self.lines.iter().map(|line| line.encode_utf16().count()).sum(), Vec::len);
        let widest = wrapped.iter().flatten().map(|line| measures.width(line, window)).fold(0., f32::max);
        let least = if self.icon.is_some() { ICON_SIZE } else { 1. };
        let height = count as f32 * measures.metrics.height as f32 + 2. * LABEL_INSET_Y;
        size(measures.text_x + widest + LABEL_INSET_X, height.max(least))
    }

    /// `paint`, which breaks the lines again for the width that the cell has got.
    fn render(&self, width: f32, state: &CellState, window: &Window, cx: &App) -> AnyElement {
        let measures = self.measures(window, cx);
        let theme = cx.theme();
        let color = if state.selected { tree::selection_foreground(theme, state.focused && state.lead) } else { tree::foreground(theme) };
        let icon_y = if self.icon_in_middle { ((state.row_height - ICON_SIZE) / 2.).trunc() } else { LABEL_INSET_Y };
        let icon = self.icon.clone().map(|path| div().absolute().left_0().top(px(icon_y)).size(px(ICON_SIZE)).child(crate::icon(path)));
        let (line_height, ascent) = (measures.metrics.height, measures.metrics.ascent);
        let text = |text: SharedString, x: f32, line: usize| {
            let baseline = LABEL_INSET_Y as i32 + ascent + line as i32 * line_height;
            let text = crate::form::text_at(text, x, baseline, measures.font_size, color, cx);
            if self.bold { text.font_weight(FontWeight::BOLD) } else { text }
        };
        let wrapped = self.wrapped(width, &measures, window);
        let prefix = wrapped.is_some() && !self.prefix.is_empty();
        let prefix = prefix.then(|| text(self.prefix.clone(), measures.text_x - measures.prefix_width + 1., 0));
        let lines = wrapped.unwrap_or_default().into_iter().enumerate();
        let lines = lines.map(|(index, line)| text(line.into(), measures.text_x, index));
        div().relative().size_full().overflow_hidden().children(icon).children(prefix).children(lines).into_any_element()
    }
}

/// `calculateWraps` for one line of text: broken after the last space that fits, or in a word that is too long on its own.
fn wrap(line: &str, printable: f32, width: impl Fn(&str) -> f32) -> Vec<String> {
    let line: Vec<char> = line.chars().collect();
    let Some(last) = line.len().checked_sub(1) else { return vec![String::new()] };
    let mut wraps = Vec::new();
    let mut first = 0;
    while first <= last {
        let mut end = last_visible(&line, printable, first, last, &width);
        if end < last
            && !line[end + 1].is_whitespace()
            && let Some(space) = (first..=end + 1).rev().find(|&index| line[index].is_whitespace())
            && space > first
        {
            end = space;
        }
        wraps.push(line[first..=end].iter().collect());
        first = end + 1;
        while first <= last && line[first].is_whitespace() {
            first += 1;
        }
    }
    wraps
}

/// `calculateLastVisibleChar`: from a guess by the text's average width, a character at a time.
fn last_visible(line: &[char], view: f32, first: usize, last: usize, width: &impl Fn(&str) -> f32) -> usize {
    if first == last {
        return last;
    }
    let width_to = |end: usize| width(&line[first..=end].iter().collect::<String>());
    let char_width = |index: usize| width(line[index].encode_utf8(&mut [0; 4]));
    let total = width_to(last);
    if total == 0. || view > total {
        return last;
    }
    let guess = ((last - first + 1) as f32 * view / total).trunc() - 1.;
    let mut index = first + guess.max(0.) as usize;
    let mut current = width_to(index);
    loop {
        if current > view {
            // The guess may be the first character already.
            if index <= first + 1 {
                return first;
            }
            index -= 1;
            current -= char_width(index + 1);
            if current <= view {
                return index;
            }
        } else {
            index += 1;
            if index > last {
                return last;
            }
            current += char_width(index);
            if current >= view {
                return index - 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, point};

    use super::*;
    use crate::tree::{TreeLayout, TreeNode};

    #[test]
    fn lines_break_as_in_the_reference() {
        // Its answers for these widths of a cell, in a font with letters 8 wide.
        let cases = [
            (16., "cannot find value `count` in this scope", "c|a|n|n|o|t|f|i|n|d|v|a|l|u|e|`|c|o|u|n|t|`|i|n|t|h|i|s|s|c|o|p|e"),
            (45., "cannot find value `count` in this scope", "canno|t |find |value|`coun|t` in|this |scope"),
            (78., "cannot find value `count` in this scope", "cannot |find |value |`count` |in this |scope"),
            (125., "cannot find value `count` in this scope", "cannot find |value `count` |in this scope"),
            (205., "cannot find value `count` in this scope", "cannot find value `count`|in this scope"),
            (325., "cannot find value `count` in this scope", "cannot find value `count` in this scope"),
            (45., "unused import: `std::collections::a_name`", "unuse|d |impor|t: |`std:|:coll|ectio|ns::a|_name|`"),
            (125., "unused import: `std::collections::a_name`", "unused import: |`std::collectio|ns::a_name`"),
            (205., "unused import: `std::collections::a_name`", "unused import: |`std::collections::a_name|`"),
            (16., "  two   spaces  in  a row ", " |t|w|o|s|p|a|c|e|s|i|n|a|r|o|w"),
            (45., "  two   spaces  in  a row ", "  two|space|s  in|a row"),
            (78., "  two   spaces  in  a row ", "  two   |spaces  |in  a row"),
            (125., "  two   spaces  in  a row ", "  two   spaces |in  a row "),
            (205., "  two   spaces  in  a row ", "  two   spaces  in  a row"),
            (325., "  two   spaces  in  a row ", "  two   spaces  in  a row "),
            (16., "word", "w|o|r|d"),
            (325., "word", "word"),
            (16., "", ""),
        ];
        for (width, text, lines) in cases {
            let wrapped = wrap(text, width - 2. * LABEL_INSET_X, |text| text.chars().count() as f32 * 8.);
            assert_eq!(wrapped.join("|"), lines, "{text:?} in {width}");
        }
    }

    #[gpui::test]
    fn the_rows_are_as_high_as_their_lines(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::tree::bind_keys(cx);
        });
        // Each node has as many lines as its number says.
        let (tree, mut cx) = cx.add_window_view(|_, cx| {
            let layout = TreeLayout { inset_top: 4., inset_bottom: 4., ..TreeLayout::from_theme(cx) };
            let mut tree = Tree::new(layout, |_, _, _, _| crate::tree::paint_nothing(), cx);
            let cell = |&lines: &usize, _: &App| MultilineCell { lines: vec!["a".into(); lines], ..Default::default() };
            install(&mut tree, cell, cx);
            tree.set_roots(vec![TreeNode::branch(1, vec![TreeNode::leaf(3), TreeNode::leaf(2)]), TreeNode::leaf(5), TreeNode::leaf(4)], cx);
            tree
        });
        let cx = &mut cx;
        cx.simulate_resize(size(px(200.), px(120.)));
        cx.run_until_parked_with_frame();
        let line = cx.update(|_, cx| {
            let theme = cx.theme();
            FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx).height as f32
        });
        let press = |y: f32, cx: &mut gpui::VisualTestContext| {
            cx.simulate_click(point(px(100.), px(y)), Modifiers::none());
            cx.run_until_parked_with_frame();
            tree.read_with(cx, |tree, _| tree.selected().copied())
        };
        let place = |id: usize, cx: &mut gpui::VisualTestContext| {
            let bounds = tree.read_with(cx, |tree, _| tree.renderer_bounds(&id, 10.)).expect("a row");
            (f32::from(bounds.top()), f32::from(bounds.size.height))
        };
        assert_eq!([1, 5, 4].map(|id| place(id, cx)), [(4., line + 2.), (line + 6., 5. * line + 2.), (6. * line + 8., 4. * line + 2.)]);
        assert_eq!([5., line + 7., 6. * line + 7.].map(|y| press(y, cx)), [Some(1), Some(5), Some(5)]);
        // Opening a node moves those below it down.
        tree.update(cx, |tree, cx| tree.set_expanded(1, true, cx));
        cx.run_until_parked_with_frame();
        assert_eq!(
            [3, 2, 5].map(|id| place(id, cx)),
            [(line + 6., 3. * line + 2.), (4. * line + 8., 2. * line + 2.), (6. * line + 10., 5. * line + 2.)]
        );
        // The keys bring the row they go to into view, all of it if it fits.
        cx.simulate_keystrokes("end");
        cx.run_until_parked_with_frame();
        let (top, height) = place(4, cx);
        assert_eq!(tree.read_with(cx, |tree, _| tree.selected().copied()), Some(4));
        assert!(top >= 0. && top + height <= 120., "at {top}, {height} high");
    }
}
