// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/structure-view-impl/frontend/src/FileStructurePopup.kt
// - platform/structure-view-impl/src/com/intellij/ide/structureView/newStructureView/StructureViewComponent.java
// - platform/lsp-impl/structureView/src/impl/structureView/LspStructureViewFactory.kt

//! What a file declares, as the File Structure popup and the Structure tool window show it.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::App;
use jolt_lsp::FileSymbol;
use jolt_ui::ActiveTheme as _;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::tree::TreeNode;

/// `StructureUiModel.minimumAutoExpandDepth`: the root, which doesn't show, is the first level.
pub(crate) const EXPANDED_LEVELS: usize = 2;
/// `FontUtil.spaceAndThinSpace`, `PresentationData`'s location prefix.
const LOCATION_PREFIX: &str = " \u{2009}";

/// The names of a symbol and those it is in, outermost first, each with how many of that name come before it there.
pub(crate) type Key = Rc<[(String, usize)]>;

/// A symbol of the file; its number is its place in the list.
pub(crate) struct Node {
    pub symbol: FileSymbol,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

/// The file's symbols, each after the one it is in.
#[derive(Default)]
pub(crate) struct Nodes {
    pub all: Vec<Node>,
    pub top: Vec<usize>,
}

impl Nodes {
    pub fn new(symbols: Vec<FileSymbol>) -> Self {
        let mut nodes = Self::default();
        nodes.top = nodes.add(symbols, None);
        nodes
    }

    fn add(&mut self, symbols: Vec<FileSymbol>, parent: Option<usize>) -> Vec<usize> {
        let add = |mut symbol: FileSymbol| {
            let (id, children) = (self.all.len(), std::mem::take(&mut symbol.children));
            self.all.push(Node { symbol, parent, children: Vec::new() });
            self.all[id].children = self.add(children, Some(id));
            id
        };
        symbols.into_iter().map(add).collect()
    }

    /// `findSymbolsAroundOffset`: the innermost symbol around a place.
    pub fn around(&self, offset: usize) -> Option<usize> {
        let (mut level, mut found) = (&self.top, None);
        let contains = |id: &&usize| {
            let range = &self.all[**id].symbol.range;
            (range.start..=range.end).contains(&offset)
        };
        while let Some(&id) = level.iter().find(contains) {
            (level, found) = (&self.all[id].children, Some(id));
        }
        found
    }

    /// The tree of those that `shows` and all they are in; without it, of all.
    pub fn tree(&self, ids: &[usize], shows: Option<&dyn Fn(&str) -> bool>) -> Vec<TreeNode<usize>> {
        let node = |&id: &usize| {
            let node = &self.all[id];
            let children = self.tree(&node.children, shows);
            let kept = !children.is_empty() || shows.is_none_or(|shows| shows(&node.symbol.name));
            kept.then(|| if children.is_empty() { TreeNode::leaf(id) } else { TreeNode::branch(id, children) })
        };
        ids.iter().filter_map(node).collect()
    }

    /// What names each symbol after an edit too.
    pub fn keys(&self) -> Vec<Key> {
        let mut keys: Vec<Key> = Vec::with_capacity(self.all.len());
        let mut seen: HashMap<(Option<usize>, &str), usize> = HashMap::new();
        for node in &self.all {
            let count = seen.entry((node.parent, &node.symbol.name)).or_default();
            let mut key = node.parent.map(|parent| keys[parent].to_vec()).unwrap_or_default();
            key.push((node.symbol.name.clone(), *count));
            *count += 1;
            keys.push(key.into());
        }
        keys
    }

    pub fn ancestors(&self, id: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(id), |&id| self.all[id].parent)
    }

    /// `MyTreeSpeedSearch.findElement`: of the best matches, one in the symbol the caret is in, else one beside that
    /// symbol, else one further inside it, else the first.
    pub fn pick(&self, best: &[usize], current: Option<usize>) -> usize {
        let parent = |id: usize| self.all[id].parent;
        let find = |test: &dyn Fn(usize) -> bool| best.iter().position(|&id| test(id));
        let near = current.and_then(|current| {
            find(&|id| parent(id) == Some(current))
                .or_else(|| parent(current).and_then(|above| find(&|id| parent(id) == Some(above))))
                .or_else(|| find(&|id| self.ancestors(id).any(|id| id == current)))
        });
        near.unwrap_or(0)
    }
}

/// The nodes of the first `levels` that have children.
pub(crate) fn expand(nodes: &[TreeNode<usize>], levels: usize, expanded: &mut Vec<usize>) {
    for node in nodes.iter().filter(|node| levels > 0 && !node.leaf) {
        expanded.push(node.id);
        expand(&node.children, levels - 1, expanded);
    }
}

/// `NodeRenderer` for an `LspDocumentSymbolTreeElement`: its name, then its detail in gray.
pub(crate) fn cell(symbol: &FileSymbol, row_height: f32, cx: &App) -> ColoredCell {
    let theme = cx.theme();
    let gray = jolt_ui::current_theme::window::info_foreground(theme);
    let name = Fragment::new(symbol.name.clone(), jolt_ui::current_theme::tree::foreground(theme)).strikeout(symbol.deprecated);
    let detail = symbol.detail.as_ref().filter(|detail| !detail.is_empty());
    ColoredCell::new(row_height)
        .icon(crate::search_everywhere::symbol_icon(symbol.kind))
        .append(name)
        .append_all(detail.map(|detail| Fragment::new(format!("{LOCATION_PREFIX}{detail}"), gray).strikeout(symbol.deprecated)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolt_lsp::types::SymbolKind;

    fn symbol(name: &str, range: std::ops::Range<usize>, children: Vec<FileSymbol>) -> FileSymbol {
        FileSymbol { name: name.into(), detail: None, kind: SymbolKind::CLASS, deprecated: false, start: range.start, range, children }
    }

    fn nodes() -> Nodes {
        let shape = symbol("Shape", 0..30, vec![symbol("area", 5..10, vec![]), symbol("name", 12..20, vec![])]);
        Nodes::new(vec![shape, symbol("Circle", 31..60, vec![symbol("area", 40..50, vec![])])])
    }

    #[test]
    fn the_innermost_symbol_around_the_caret() {
        let nodes = nodes();
        assert_eq!([0, 7, 10, 11, 45, 70].map(|at| nodes.around(at)), [Some(0), Some(1), Some(1), Some(0), Some(4), None]);
    }

    #[test]
    fn keys_tell_symbols_of_one_name_apart() {
        let nodes = Nodes::new(vec![symbol("a", 0..1, vec![]), symbol("a", 2..5, vec![symbol("a", 3..4, vec![])])]);
        let key = |parts: &[usize]| parts.iter().map(|&count| ("a".to_owned(), count)).collect::<Key>();
        assert_eq!(nodes.keys(), [key(&[0]), key(&[1]), key(&[1, 0])]);
    }

    #[test]
    fn narrowing_keeps_what_the_matches_are_in() {
        let nodes = nodes();
        let tree = nodes.tree(&nodes.top, Some(&|name| name == "name"));
        assert_eq!((tree.len(), tree[0].id, tree[0].children[0].id, tree[0].children.len()), (1, 0, 2, 1));
        assert_eq!(nodes.tree(&nodes.top, None).len(), 2);
    }

    #[test]
    fn the_nearest_of_the_best_matches() {
        let nodes = nodes();
        let best = [1, 4];
        assert_eq!([None, Some(3), Some(4), Some(2)].map(|current| best[nodes.pick(&best, current)]), [1, 4, 4, 1]);
    }
}
