// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/FileNestingBuilder.java
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/ProjectViewInplaceCommentProducerImpl.kt
// - platform/lang-impl/src/com/intellij/ide/scopeView/ScopeViewTreeModel.java
// - platform/lang-impl/src/com/intellij/ide/scratch/ScratchTreeStructureProvider.java
// - platform/util-rt/src/com/intellij/openapi/util/text/StringUtilRt.java

use super::*;
use std::collections::BTreeSet;

pub(super) type Rules = Vec<(String, String)>;

// FileNestingBuilder.getNestingRules: A -> B -> C also implies A -> C.
// Track visited suffixes to terminate even when the user enters a cycle.
pub(super) fn closure(rules: &[(String, String)]) -> Rules {
    let mut pairs = BTreeSet::new();
    for (parent, child) in rules {
        let mut todo = vec![child];
        while let Some(next) = todo.pop() {
            if parent.is_empty() || next.is_empty() || parent == next || !pairs.insert((parent.clone(), next.clone())) {
                continue;
            }
            todo.extend(rules.iter().filter(|(p, _)| p == next).map(|(_, c)| c));
        }
    }
    pairs.into_iter().collect()
}

fn prefix<'a>(name: &'a str, suffix: &str) -> Option<&'a str> {
    let cut = name.len().checked_sub(suffix.len())?;
    name.get(cut..)?.eq_ignore_ascii_case(suffix).then(|| &name[..cut])
}

/// Match suffixes ignoring case, but key each edge by the exact base name.
/// The longer suffix wins for overlapping rules such as .js -> .min.js.
fn groups(files: &[(&MachinePathBuf, bool)], rules: &Rules) -> HashMap<MachinePathBuf, Vec<MachinePathBuf>> {
    let mut children = HashSet::new();
    let mut edges = Vec::new();
    for (parent, child) in rules {
        let mut by_base: HashMap<&str, (Option<&MachinePathBuf>, Option<&MachinePathBuf>)> = HashMap::new();
        for (file, dir) in files {
            if *dir {
                continue;
            }
            let Some(name) = file.file_name().and_then(|s| s.to_str()) else { continue };
            let (p, c) = (prefix(name, parent), prefix(name, child));
            if let Some(base) = p
                && (c.is_none() || parent.len() > child.len())
            {
                by_base.entry(base).or_default().0 = Some(file);
            } else if let Some(base) = c {
                by_base.entry(base).or_default().1 = Some(file);
            }
        }
        for (p, c) in by_base.into_values() {
            if let (Some(p), Some(c)) = (p, c) {
                children.insert(c);
                edges.push((p, c));
            }
        }
    }
    // A child cannot also be a parent. Keep the model's sort order.
    let mut parents = HashMap::new();
    for (p, c) in edges {
        if !children.contains(p) {
            parents.entry(c).or_insert(p);
        }
    }
    let mut groups = HashMap::<_, Vec<_>>::new();
    for (file, _) in files {
        if let Some(p) = parents.get(file) {
            groups.entry((*p).clone()).or_default().push((*file).clone());
        }
    }
    groups
}

/// `StringUtilRt.formatFileSize`.
pub(crate) fn file_size(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".into();
    }
    // StringUtilRt.rankForFileSize raises a value that rounds to 1000.
    let rank = (((bytes as f64).log10() + 0.0000021714778384307465) / 3.) as usize;
    let value = format!("{:.2}", bytes as f64 / 1000f64.powi(rank as i32));
    format!("{} {}", value.trim_end_matches('0').trim_end_matches('.'), ["B", "kB", "MB", "GB", "TB", "PB", "EB"][rank])
}

#[derive(Default)]
pub(super) struct Presentation {
    /// `ProjectViewPane.MyProjectViewTree.setFont`: the names are a point larger.
    pub bigger_font: bool,
    pub folders: Folders,
    /// Folders that aren't known, but matter for what shows.
    pub missing: HashSet<MachinePathBuf>,
    pub labels: HashMap<MachinePathBuf, String>,
    pub details: HashMap<MachinePathBuf, String>,
    /// The folders of the files opened alone.
    pub locations: HashMap<MachinePathBuf, gpui::SharedString>,
    pub parents: HashMap<MachinePathBuf, MachinePathBuf>,
    pub files_with_children: HashSet<MachinePathBuf>,
    pub compacted: HashMap<MachinePathBuf, MachinePathBuf>,
    /// The folders without children, which have no control to expand them (`AsyncTreeModel.isLeaf`).
    pub empty_folders: HashSet<MachinePathBuf>,
    /// How deep below the expansion anchor the deepest listed folder is.
    pub deepest: usize,
    /// The files and folders cut to the clipboard.
    pub cut: HashSet<MachinePathBuf>,
    /// The files with errors, and what they are in.
    pub with_problems: HashSet<MachinePathBuf>,
}

impl Presentation {
    pub fn name(&self, path: &MachinePath) -> String {
        self.labels.get(path).cloned().unwrap_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned())
    }

    /// `hasProblemFileBeneath`: `files` have errors, which shows on the folders they are in too, up to `root`, and on
    /// the files they are nested under.
    pub fn mark_problems<'a>(&mut self, files: impl Iterator<Item = &'a MachinePathBuf>, root: &MachinePath) {
        self.with_problems.clear();
        for file in files {
            self.with_problems.extend(file.ancestors().take_while(|path| path.starts_with(root)).map(MachinePath::to_owned));
            self.with_problems.extend(self.parents.get(file).cloned());
        }
    }

    pub fn build(
        &mut self,
        root: MachinePathBuf,
        expanded: &mut HashSet<MachinePathBuf>,
        anchor: Option<(&MachinePath, usize)>,
        model: &Model,
    ) -> Vec<TreeNode<MachinePathBuf>> {
        if model.pane == Pane::Project && crate::scratches::is_place(&root) {
            self.labels.insert(root.clone(), crate::scratches::PLACE.into());
        }
        let mut roots = vec![self.directory(root, false, expanded, anchor, model)];
        if model.pane == Pane::Project && !model.hide_scratches {
            // ScratchTreeStructureProvider.MyProjectNode is synthetic. Its empty
            // ID can never collide with a project's absolute paths.
            let id = MachinePathBuf::new();
            self.labels.insert(id.clone(), Pane::Scratches.name().into());
            let mut types = vec![];
            if expanded.contains(&id)
                && let Some(path) = scratch_dir()
            {
                match model.folders.get(&path) {
                    Some(listing) if listing.entries.is_empty() => {}
                    Some(_) => {
                        self.labels.insert(path.clone(), "Scratches".into());
                        types.push(self.directory(path, false, expanded, anchor, model));
                    }
                    None => _ = self.missing.insert(path),
                }
            }
            roots.push(TreeNode::branch(id, types));
        } else if model.pane == Pane::Project && !model.opened.is_empty() {
            // In their own window, the scratch files have these beside them.
            let id = MachinePathBuf::new();
            self.labels.insert(id.clone(), crate::opened_files::NAME.into());
            let mut files = vec![];
            if expanded.contains(&id) {
                for path in &model.opened {
                    self.file(path, model);
                    self.locations.insert(path.clone(), location(path.parent().unwrap_or(path)));
                    files.push(TreeNode::leaf(path.clone()));
                }
            }
            roots.push(TreeNode::branch(id, files));
        }
        roots
    }

    fn file(&mut self, path: &MachinePath, model: &Model) {
        if !model.details {
            return;
        }
        let Some(entry) = model.folders.entry(path) else {
            return self.missing.extend(path.parent().filter(|folder| model.folders.get(folder).is_none()).map(MachinePath::to_owned));
        };
        if let Some(details) = entry.details {
            let date: chrono::DateTime<chrono::Local> = details.modified.into();
            let time = date.format(jolt_ui::date_format::TIME_FORMAT);
            self.details.insert(path.to_owned(), format!("{}, {time}, {}", date.format("%d/%m/%Y"), file_size(details.size)));
        }
    }

    /// `anchor` expands its subtree down to the given depth below it (its own children at 1).
    fn directory(
        &mut self,
        path: MachinePathBuf,
        is_link: bool,
        expanded: &mut HashSet<MachinePathBuf>,
        anchor: Option<(&MachinePath, usize)>,
        model: &Model,
    ) -> TreeNode<MachinePathBuf> {
        let below = anchor.and_then(|(a, _)| path.strip_prefix(a).ok()).map(|p| p.components().count());
        if let Some(below) = below {
            self.deepest = self.deepest.max(below);
        }
        let recursive = anchor.is_some_and(|(a, depth)| path == a || (!is_link && below.is_some_and(|below| below < depth)));
        if recursive {
            expanded.insert(path.clone());
        }
        let mut nodes = vec![];
        let children = expanded.contains(&path).then(|| model.children(&path));
        if let Some(None) = children {
            self.missing.insert(path.clone());
        }
        let is_known = children.as_ref().is_some_and(Option::is_some);
        if let Some(entries) = children.flatten() {
            let mut nested = if model.pane == Pane::Project && !model.disable_nesting && !model.rules.is_empty() {
                groups(&entries.iter().map(|entry| (&entry.path, entry.is_folder)).collect::<Vec<_>>(), &model.rules)
            } else {
                HashMap::new()
            };
            for (parent, children) in &nested {
                self.files_with_children.insert(parent.clone());
                for child in children {
                    self.parents.insert(child.clone(), parent.clone());
                }
            }
            for mut child in entries {
                if child.is_folder {
                    if model.compact {
                        let mut chain = vec![];
                        while !child.is_link && matches!(model.amount(&child.path), None | Some(FolderAmount::OneFolder)) {
                            let Some(next) = model.children(&child.path) else {
                                self.missing.insert(child.path.clone());
                                break;
                            };
                            let [only] = next.as_slice() else { break };
                            if !only.is_folder || model.sources.iter().any(|(p, _)| *p == only.path) {
                                break;
                            }
                            chain.push(child.path.clone());
                            child = only;
                        }
                        if !chain.is_empty() {
                            let sep = if model.pane == Pane::Packages { "." } else { "/" };
                            let names: Vec<_> = child.path.strip_prefix(&path).unwrap().iter().map(|name| name.to_string_lossy()).collect();
                            self.labels.insert(child.path.clone(), names.join(sep));
                            for middle in chain {
                                self.compacted.insert(middle, child.path.clone());
                            }
                        }
                    }
                    nodes.push(self.directory(child.path.clone(), child.is_link, expanded, anchor, model));
                } else if !self.parents.contains_key(&child.path) {
                    let child = child.path.clone();
                    self.file(&child, model);
                    if let Some(children) = nested.remove(&child) {
                        if recursive || anchor.is_some_and(|(a, _)| a == child.as_path()) {
                            expanded.insert(child.clone());
                        }
                        for file in &children {
                            self.file(file, model);
                        }
                        nodes.push(TreeNode::branch(child, children.into_iter().map(TreeNode::leaf).collect()));
                    } else {
                        nodes.push(TreeNode::leaf(child));
                    }
                }
            }
        }
        let is_empty = if is_known {
            nodes.is_empty()
        } else {
            let amount = model.amount(&path);
            if amount.is_none() {
                self.missing.insert(path.clone());
            }
            amount == Some(FolderAmount::Nothing)
        };
        if is_empty {
            self.empty_folders.insert(path.clone());
        }
        TreeNode { id: path, leaf: is_empty, children: nodes }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_files_use_longest_suffix_and_flatten_chains() {
        let rules = closure(&[(".js".into(), ".min.js".into()), (".min.js".into(), ".js.map".into())]);
        let entries = ["x.js", "x.MIN.js", "x.js.map", "X.js.map", "other.js"].map(MachinePathBuf::from);
        assert_eq!(
            groups(&entries.each_ref().map(|path| (path, false)), &rules),
            HashMap::from([(MachinePathBuf::from("x.js"), vec![MachinePathBuf::from("x.MIN.js"), MachinePathBuf::from("x.js.map")])])
        );
    }
    #[test]
    fn compact_rows_keep_real_paths_and_stop_at_files() {
        let root = MachinePathBuf::from("/p");
        let last = root.join("src/a/b");
        let folders = [(root.clone(), "src/"), (root.join("src"), "a/"), (root.join("src/a"), "b/")];
        let mut folders: Vec<_> = folders.iter().map(|(folder, name)| Folders::of_test(folder, &[name])).collect();
        folders.push(Folders::of_test(&last, &["other/", "demo.txt"]));
        let mut state = HashSet::from([root.clone(), last.clone()]);
        let mut rows = Presentation::default();
        let mut model = Model { folders: folders.into_iter().reduce(Folders::and).unwrap(), ..Model::default() };
        model.compact = true;
        model.hide_scratches = true;
        let roots = rows.build(root.clone(), &mut state, None, &model);
        let compact = &roots[0].children[0];
        assert_eq!(compact.id, last);
        assert_eq!(rows.name(&last), "src/a/b");
        assert_eq!(rows.compacted[&root.join("src")], last);
        assert_eq!(compact.children.len(), 2);
        // It has a single folder, which isn't known.
        assert_eq!((rows.missing, compact.children[0].leaf), (HashSet::from([last.join("other")]), false));
    }

    #[test]
    fn files_with_errors_mark_what_they_are_under() {
        let root = MachinePath::new("/project");
        let mut rows = Presentation::default();
        rows.parents.insert(root.join("web/x.min.js"), root.join("web/x.js"));
        let files = ["src/a/b.rs", "web/x.min.js"].map(|file| root.join(file));
        rows.mark_problems(files.iter(), root);
        let marked = ["", "src", "src/a", "src/a/b.rs", "web", "web/x.js", "web/x.min.js"].map(|path| root.join(path));
        assert_eq!(rows.with_problems, HashSet::from(marked));
        rows.mark_problems([].iter(), root);
        assert!(rows.with_problems.is_empty());
    }

    #[test]
    fn cycles_leave_files_visible() {
        let rules = closure(&[(".a".into(), ".b".into()), (".b".into(), ".a".into())]);
        let files = ["foo.a", "foo.b"].map(MachinePathBuf::from);
        assert!(groups(&files.each_ref().map(|path| (path, false)), &rules).is_empty());
    }

    #[test]
    fn size_uses_metric_units() {
        assert_eq!(file_size(0), "0 B");
        assert_eq!(file_size(1000), "1 kB");
        assert_eq!(file_size(12040), "12.04 kB");
        assert_eq!(file_size(999999), "1 MB");
    }
}
