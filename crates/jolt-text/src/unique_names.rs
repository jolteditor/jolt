// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/base/src/com/intellij/filename/UniqueNameBuilder.java
// - platform/lang-impl/src/com/intellij/openapi/fileEditor/impl/UniqueVFilePathBuilderImpl.kt
// - platform/platform-tests/testSrc/com/intellij/openapi/fileEditor/UniqueNameBuilderTest.java

//! What tells files of the same name apart (`UniqueVFilePathBuilder`): the name with the folders
//! that differ, `a/x/same.txt` and `b/x/same.txt`.

use std::{collections::HashMap, path::MAIN_SEPARATOR};

use jolt_util::machine_path::MachinePath;
use jolt_util::strings::system_independent;

/// A part of a path in the trie of paths from their ends, with its leading separator.
struct Node {
    text: String,
    parent: usize,
    children: HashMap<String, usize>,
    nested_children: usize,
}

const ROOT: usize = 0;

/// `UniqueNameBuilder`.
struct UniqueNameBuilder {
    root: String,
    nodes: Vec<Node>,
}

impl UniqueNameBuilder {
    fn new(root: &MachinePath) -> Self {
        let root_node = Node { text: String::new(), parent: ROOT, children: HashMap::new(), nested_children: 0 };
        Self { root: system_independent(root), nodes: vec![root_node] }
    }

    /// `PathComponentsIterator` over the path below the root: its parts from the last, each with
    /// the separator before it.
    fn components(&self, path: &MachinePath) -> Vec<String> {
        let path = system_independent(path);
        let path = path.strip_prefix(&self.root).unwrap_or(&path);
        path.trim_start_matches('/').rsplit('/').map(|part| format!("/{part}")).collect()
    }

    fn add_path(&mut self, path: &MachinePath) {
        let mut current = ROOT;
        for text in self.components(path) {
            current = match self.nodes[current].children.get(&text) {
                Some(&child) => child,
                None => {
                    let child = self.nodes.len();
                    self.nodes.push(Node { text: text.clone(), parent: current, children: HashMap::new(), nested_children: 0 });
                    self.nodes[current].children.insert(text, child);
                    child
                }
            };
        }
        loop {
            self.nodes[current].nested_children += 1;
            if current == ROOT {
                break;
            }
            current = self.nodes[current].parent;
        }
    }

    /// The name of a path added before.
    fn short_path(&self, path: &MachinePath) -> String {
        let node = |index: usize| &self.nodes[index];
        let siblings = |index: usize| node(node(index).parent).children.len();
        let mut current = ROOT;
        let (mut file_name, mut branching, mut before_branching) = (None, None, None);
        for text in self.components(path) {
            let Some(&child) = node(current).children.get(&text) else { break };
            current = child;
            file_name.get_or_insert(current);
            if before_branching.is_none() && branching.is_some() && node(current).children.len() <= 1 {
                let parent = node(node(current).parent);
                if parent.nested_children <= parent.children.len() {
                    before_branching = Some(current);
                }
            }
            if node(current).children.len() != 1 && branching.is_none() {
                branching = Some(current);
            }
        }
        let start = before_branching.unwrap_or(current);
        let mut name = String::new();
        let mut at = start;
        while at != ROOT {
            if Some(at) != file_name && at != start && siblings(at) == 1 {
                name.push(MAIN_SEPARATOR);
                name.push('\u{2026}');
                // One ellipsis for several parts in a row.
                loop {
                    at = node(at).parent;
                    if Some(at) == file_name || siblings(at) != 1 {
                        break;
                    }
                }
            } else {
                if at != start {
                    name.push(MAIN_SEPARATOR);
                }
                name.push_str(&node(at).text[1..]);
                at = node(at).parent;
            }
        }
        name
    }
}

/// `getUniqueNameAmongFiles`: the name of the file at `path`, with folders where others of
/// `files` have the same name. `root` is the project's folder.
pub fn unique_name<'a>(root: &MachinePath, path: &'a MachinePath, files: impl IntoIterator<Item = &'a MachinePath>) -> String {
    let mut same: Vec<&MachinePath> = files.into_iter().filter(|file| file.file_name() == path.file_name()).collect();
    same.push(path);
    same.sort_unstable();
    same.dedup();
    unique_name_among(root, path, same)
}

/// The same where `files` has the file itself, and others of the same path (a file and its revisions) count as others.
pub fn unique_name_among<'a>(root: &MachinePath, path: &'a MachinePath, files: impl IntoIterator<Item = &'a MachinePath>) -> String {
    let same: Vec<&MachinePath> = files.into_iter().filter(|file| file.file_name() == path.file_name()).collect();
    if same.len() < 2 {
        return path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    }
    let mut builder = UniqueNameBuilder::new(root);
    for file in same {
        builder.add_path(file);
    }
    builder.short_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names<const N: usize>(paths: [&str; N]) -> [String; N] {
        let files = paths.map(|path| MachinePath::new("/work").join(path));
        std::array::from_fn(|index| {
            unique_name(MachinePath::new("/work"), &files[index], files.iter().map(|file| file.as_path())).replace(MAIN_SEPARATOR, "/")
        })
    }

    #[test]
    fn a_name_used_once_stands_alone() {
        assert_eq!(names(["src/a.rs", "src/b.rs"]), ["a.rs", "b.rs"]);
    }

    /// As the reference build names them.
    #[test]
    fn same_names_show_the_folders_that_differ() {
        assert_eq!(names(["src/mod.rs", "tests/mod.rs"]), ["src/mod.rs", "tests/mod.rs"]);
        assert_eq!(names(["p/a/x/s.txt", "p/b/x/s.txt", "p/c/s.txt", "p/s.txt"])[..3], ["a/x/s.txt", "b/x/s.txt", "p/c/s.txt"]);
    }

    /// `UniqueNameBuilderTest`.
    #[test]
    fn long_paths_are_shortened() {
        assert_eq!(names(["foo/buy/index.html", "bar/buy/index.html"]), ["foo/…/index.html", "bar/…/index.html"]);
        assert_eq!(names(["build/scripts/l.gant", "community/build/scripts/l.gant"]), ["build/…/l.gant", "community/…/l.gant"]);
        assert_eq!(
            names(["pycharm/download/index.html", "pycharm/documentation/index.html", "fabrique/download/index.html"]),
            ["pycharm/download/index.html", "pycharm/documentation/index.html", "fabrique/download/index.html"]
        );
        assert_eq!(
            names([
                "foo1/bar/baar/baz1/qux/quux1/quuux/index.html",
                "foo2/bar/baar/baz2/qux/quux2/quuux/index.html",
                "foo2/bar/baar/baz1/qux/quux1/quuux/index.html",
                "foo2/bar/baz2/qux/quux2/quuux/index.html",
                "foo1/bar/qux/quux1/quuux/index.html",
                "foo2/qux/quux2/quuux/index.html",
            ]),
            [
                "foo1/…/baz1/…/quux1/…/index.html",
                "baar/baz2/…/quux2/…/index.html",
                "foo2/…/baz1/…/quux1/…/index.html",
                "bar/baz2/…/quux2/…/index.html",
                "foo1/bar/…/quux1/…/index.html",
                "foo2/…/quux2/…/index.html",
            ]
        );
    }
}
