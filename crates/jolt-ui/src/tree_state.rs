// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ide/util/treeView/TreeState.java.

//! What of a tree is expanded and selected (`TreeState`), saved by the way from its top to each node and applied to other nodes:
//! where a step isn't found, the selection goes on with the node at the same index.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

/// A node as the state sees it.
pub trait StateNode: Sized {
    /// The node and its user object.
    type Id: Clone + Eq + Hash;
    /// What a node is matched by (`SerializablePathElement`).
    type Element: Clone + Eq;

    fn id(&self) -> &Self::Id;

    fn children(&self) -> &[Self];

    /// The nodes merged into this one, from the top, and itself (`PathElementIdProvider.getFlattenedElements`). `parent` is the node
    /// above.
    fn elements(&self, parent: Option<&Self>) -> Vec<Self::Element>;
}

/// `TreeState.PathElement`.
struct Step<N: StateNode> {
    element: N::Element,
    index: usize,
    /// None for nodes merged with others (`createPath`).
    object: Option<N::Id>,
}

pub struct TreeState<N: StateNode> {
    expanded: Vec<Vec<Step<N>>>,
    selected: Vec<Vec<Step<N>>>,
}

#[derive(PartialEq)]
enum Match {
    Object,
    Element,
}

impl<N: StateNode> TreeState<N> {
    /// `createOn`: the state of a tree of `nodes` under a hidden root, `selected` in the order they were selected.
    pub fn new(nodes: &[N], expanded: &HashSet<N::Id>, selected: &[N::Id]) -> Self {
        struct Walk<'a, N: StateNode> {
            expanded: &'a HashSet<N::Id>,
            selected: HashMap<&'a N::Id, usize>,
            path: Vec<(&'a N, usize)>,
            state: TreeState<N>,
            found: Vec<(usize, Vec<Step<N>>)>,
        }
        impl<'a, N: StateNode> Walk<'a, N> {
            fn nodes(&mut self, nodes: &'a [N], visible: bool) {
                for (index, node) in nodes.iter().enumerate() {
                    self.path.push((node, index));
                    let is_open = visible && self.expanded.contains(node.id()) && !node.children().is_empty();
                    if is_open {
                        self.state.expanded.push(steps(&self.path));
                    }
                    if let Some(&index) = self.selected.get(node.id()) {
                        self.found.push((index, steps(&self.path)));
                    }
                    self.nodes(node.children(), is_open);
                    self.path.pop();
                }
            }
        }
        /// `createPath`.
        fn steps<N: StateNode>(path: &[(&N, usize)]) -> Vec<Step<N>> {
            let mut steps = Vec::new();
            let mut parent = None;
            for &(node, index) in path {
                let elements = node.elements(parent);
                let object = (elements.len() == 1).then(|| node.id().clone());
                // The first of the merged nodes has this one's place, every other is the only one in the one before.
                let places = std::iter::once(index).chain(std::iter::repeat(0));
                steps.extend(elements.into_iter().zip(places).map(|(element, index)| Step { element, index, object: object.clone() }));
                parent = Some(node);
            }
            steps
        }
        let state = Self { expanded: Vec::new(), selected: Vec::new() };
        let selected = selected.iter().enumerate().map(|(index, id)| (id, index)).collect();
        let mut walk = Walk { expanded, selected, path: Vec::new(), state, found: Vec::new() };
        walk.nodes(nodes, true);
        // In the order they were selected.
        walk.found.sort_by_key(|(index, _)| *index);
        walk.state.selected = walk.found.into_iter().map(|(_, steps)| steps).collect();
        walk.state
    }

    pub fn is_empty(&self) -> bool {
        self.expanded.is_empty() && self.selected.is_empty()
    }

    /// `applyTo`: what of `nodes` is expanded and selected. `smart` opens the only child of a node with it (`SmartExpander`).
    pub fn apply(&self, nodes: &[N], smart: bool) -> (HashSet<N::Id>, Vec<N::Id>) {
        let mut expanded = HashSet::new();
        for path in &self.expanded {
            expand(path, None, nodes, smart, &mut expanded);
        }
        let mut selected: Vec<N::Id> = Vec::new();
        for path in &self.selected {
            let mut parents = Vec::new();
            if let Some(node) = find(path, None, nodes, &mut parents) {
                // `JTree.setSelectionPaths` opens what is above.
                for parent in parents {
                    open(parent, smart, &mut expanded);
                }
                if !selected.contains(node.id()) {
                    selected.push(node.id().clone());
                }
            }
        }
        (expanded, selected)
    }
}

/// Expands a node, and with `smart` its only child.
pub fn open<N: StateNode>(node: &N, smart: bool, expanded: &mut HashSet<N::Id>) {
    if !node.children().is_empty()
        && expanded.insert(node.id().clone())
        && smart
        && let [only] = node.children()
    {
        open(only, smart, expanded);
    }
}

/// `PathMatcher.tryAdvanceWithParent`: whether the path goes on with `node`, and by how many steps.
fn matches<N: StateNode>(path: &[Step<N>], parent: Option<&N>, node: &N) -> Option<(Match, usize)> {
    let first = path.first()?;
    if first.object.as_ref() == Some(node.id()) {
        return Some((Match::Object, 1));
    }
    let elements = node.elements(parent);
    let is_same = path.len() >= elements.len() && path.iter().zip(&elements).all(|(step, element)| step.element == *element);
    if is_same {
        return Some((Match::Element, elements.len()));
    }
    // `calcId`: a merged node's own.
    (elements.last() == Some(&first.element)).then_some((Match::Element, 1))
}

/// `expandImpl`: opens the nodes on the path as far as they are found.
fn expand<N: StateNode>(path: &[Step<N>], parent: Option<&N>, nodes: &[N], smart: bool, expanded: &mut HashSet<N::Id>) {
    if let Some((node, count)) = nodes.iter().find_map(|node| matches(path, parent, node).map(|(_, count)| (node, count))) {
        open(node, smart, expanded);
        expand(&path[count..], Some(node), node.children(), smart, expanded);
    }
}

/// `findPathToSelect`: the node the path leads to, with the ones above it: the same object, else one like it, else the one at the
/// same index, else the one above.
fn find<'a, N: StateNode>(path: &[Step<N>], parent: Option<&'a N>, nodes: &'a [N], parents: &mut Vec<&'a N>) -> Option<&'a N> {
    let Some(first) = path.first() else { return parent };
    let found: Vec<(&N, Match, usize)> =
        nodes.iter().filter_map(|node| matches(path, parent, node).map(|(kind, count)| (node, kind, count))).collect();
    let best = found.iter().find(|(_, kind, _)| *kind == Match::Object).or(found.first()).map(|&(node, _, count)| (node, count));
    let Some((node, count)) = best.or_else(|| Some((nodes.get(first.index).or(nodes.last())?, 1))) else { return parent };
    parents.extend(parent);
    find(&path[count..], Some(node), node.children(), parents)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Node {
        id: String,
        merged: Vec<&'static str>,
        children: Vec<Node>,
    }

    impl StateNode for Node {
        type Id = String;
        type Element = String;

        fn id(&self) -> &String {
            &self.id
        }

        fn children(&self) -> &[Self] {
            &self.children
        }

        fn elements(&self, _: Option<&Self>) -> Vec<String> {
            self.merged.iter().map(|name| (*name).to_owned()).chain([self.id.clone()]).collect()
        }
    }

    fn node(id: &str, children: Vec<Node>) -> Node {
        merged(&[], id, children)
    }

    fn merged(merged: &[&'static str], id: &str, children: Vec<Node>) -> Node {
        Node { id: id.to_owned(), merged: merged.to_vec(), children }
    }

    fn files(names: &[&str]) -> Vec<Node> {
        names.iter().map(|name| node(name, Vec::new())).collect()
    }

    /// The tree by folders from the disk's root, and by the module.
    fn by_folder() -> Vec<Node> {
        let mut children = vec![node("src", vec![node("links", files(&["json"])), node("lib", Vec::new())])];
        children.extend(files(&["big", "del"]));
        vec![node("Changes", vec![merged(&["", "tmp", "demo"], "/demo", children)])]
    }

    fn by_module() -> Vec<Node> {
        let mut nodes = by_folder();
        let top = nodes[0].children.remove(0);
        nodes[0].children.push(node("module", top.children));
        nodes
    }

    fn applied(from: &[Node], expanded: &[&str], selected: &str, to: &[Node]) -> (String, String) {
        let expanded = expanded.iter().map(|id| (*id).to_owned()).collect();
        let (expanded, selected) = TreeState::new(from, &expanded, &[selected.to_owned()]).apply(to, true);
        let mut expanded: Vec<String> = expanded.into_iter().collect();
        expanded.sort();
        (expanded.join(" "), selected.join(" "))
    }

    #[test]
    fn keeps_what_the_other_nodes_have() {
        let open = ["Changes", "module", "src"];
        assert_eq!(applied(&by_module(), &open, "lib", &by_module()), ("Changes module src".into(), "lib".into()));
        // A folder under a folded one isn't expanded.
        assert_eq!(applied(&by_module(), &["Changes", "src"], "Changes", &by_module()), ("Changes module".into(), "Changes".into()));
    }

    #[test]
    fn goes_on_by_the_index_where_a_step_is_gone() {
        // The module's place is the merged folder's.
        assert_eq!(applied(&by_module(), &["Changes", "module"], "del", &by_folder()), ("/demo Changes".into(), "del".into()));
        // Each of the merged folders is a step of its own, whose index is 0.
        let all = applied(&by_folder(), &["Changes", "/demo"], "del", &by_module());
        assert_eq!(all, ("Changes links module src".into(), "json".into()));
        // Without a node at the index the last one is selected, without children the node above.
        let flat = vec![node("Changes", files(&["a", "b"]))];
        assert_eq!(applied(&flat, &["Changes"], "b", &by_module()), ("Changes module".into(), "module".into()));
        assert_eq!(applied(&flat, &["Changes"], "b", &[node("Changes", Vec::new())]), (String::new(), "Changes".into()));
    }
}
