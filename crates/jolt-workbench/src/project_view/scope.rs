// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/scopeView/ScopeViewPane.java
// - platform/analysis-api/src/com/intellij/psi/search/scope/ProjectFilesScope.java
// - platform/analysis-api/src/com/intellij/psi/search/scope/ProjectProductionScope.java
// - platform/analysis-api/src/com/intellij/psi/search/scope/TestsScope.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/OpenFilesScope.java
// - platform/lang-impl/src/com/intellij/ide/scratch/ScratchesNamedScope.java
// - platform/vcs-impl/src/com/intellij/vcs/changes/ChangeListScope.java
// - java/java-impl/src/com/intellij/ide/projectView/impl/nodes/PackageViewProjectNode.java
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/GroupByTypeComparator.java
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/nodes/PsiFileNode.kt

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Pane {
    #[default]
    Project,
    Packages,
    Files,
    Production,
    Tests,
    Open,
    Changed,
    Scratches,
}
impl Pane {
    pub const ALL: [Self; 8] =
        [Self::Project, Self::Packages, Self::Files, Self::Production, Self::Tests, Self::Open, Self::Changed, Self::Scratches];
    pub fn name(self) -> &'static str {
        match self {
            Self::Project => "Project",
            Self::Packages => "Packages",
            Self::Files => "Project Files",
            Self::Production => "Production",
            Self::Tests => "Tests",
            Self::Open => "Open Files",
            Self::Changed => "All Changed Files",
            Self::Scratches => "Scratches and Consoles",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Sort {
    #[default]
    Name,
    Type,
    Newest,
    Oldest,
}

#[derive(Clone, Default)]
pub(super) struct Model {
    pub pane: Pane,
    pub sources: Vec<(MachinePathBuf, bool)>,
    pub folders: Folders,
    pub paths: HashSet<MachinePathBuf>,
    /// Those of `paths` that others are in.
    pub folders_of_paths: HashSet<MachinePathBuf>,
    pub sort: Sort,
    pub mix_folders: bool,
    pub hide_excluded: bool,
    pub details: bool,
    pub compact: bool,
    pub hide_scratches: bool,
    /// The files listed below the scratch files, in their own window.
    pub opened: Vec<MachinePathBuf>,
    pub disable_nesting: bool,
    pub rules: presentation::Rules,
}

impl Model {
    /// The panes that show what is excluded, if that is wanted.
    fn hides_excluded(&self) -> bool {
        self.hide_excluded || !matches!(self.pane, Pane::Project | Pane::Open | Pane::Changed | Pane::Scratches)
    }

    pub fn accepts(&self, path: &MachinePath, dir: bool, is_excluded: bool) -> bool {
        if is_excluded && self.hides_excluded() {
            return false;
        }
        match self.pane {
            Pane::Project | Pane::Files | Pane::Scratches => true,
            Pane::Open | Pane::Changed => self.paths.contains(path),
            Pane::Production | Pane::Tests | Pane::Packages => {
                let matches = |test: bool| self.pane == Pane::Packages || test == (self.pane == Pane::Tests);
                (dir && self.sources.iter().any(|(p, test)| matches(*test) && p.starts_with(path)))
                    || self
                        .sources
                        .iter()
                        .filter(|(p, _)| path.starts_with(p))
                        .max_by_key(|(p, _)| p.components().count())
                        .is_some_and(|(_, test)| matches(*test))
            }
        }
    }
    pub fn set_paths(&mut self, root: &MachinePath, paths: impl IntoIterator<Item = MachinePathBuf>) {
        self.paths.clear();
        self.folders_of_paths.clear();
        for file in paths {
            let file = root.join(file);
            for path in file.ancestors().take_while(|p| p.starts_with(root)) {
                if path != file {
                    self.folders_of_paths.insert(path.to_owned());
                }
                if !self.paths.insert(path.to_owned()) {
                    break;
                }
            }
        }
    }
    /// How much a folder shows. `None` if that can't be told without what it has.
    pub fn amount(&self, folder: &MachinePath) -> Option<FolderAmount> {
        if let Some(listing) = self.folders.get(folder) {
            let mut shown = listing.entries.iter().filter(|entry| self.shows(entry));
            return Some(match (shown.next(), shown.next()) {
                (None, _) => FolderAmount::Nothing,
                (Some(only), None) if only.is_folder => FolderAmount::OneFolder,
                _ => FolderAmount::More,
            });
        }
        let contents = self.folders.entry(folder)?.contents?;
        let shown = if self.hides_excluded() { contents.included } else { contents.all };
        match self.pane {
            Pane::Project | Pane::Files | Pane::Scratches => Some(shown),
            Pane::Production | Pane::Tests | Pane::Packages => Some(shown).filter(|shown| *shown == FolderAmount::Nothing),
            Pane::Open | Pane::Changed => (!self.folders_of_paths.contains(folder)).then_some(FolderAmount::Nothing),
        }
    }

    pub fn shows(&self, entry: &Entry) -> bool {
        self.accepts(&entry.path, entry.is_folder, entry.is_excluded)
    }

    /// What a folder shows. `None` if it isn't known what it has.
    pub fn children(&self, folder: &MachinePath) -> Option<Vec<&Entry>> {
        let mut entries: Vec<_> = self.folders.get(folder)?.entries.iter().filter(|entry| self.shows(entry)).collect();
        self.sort(&mut entries);
        Some(entries)
    }

    /// `GroupByTypeComparator`: in the order the view sorts by, then by name (`FileNameComparator`).
    pub fn sort(&self, entries: &mut Vec<&Entry>) {
        let key = |entry: &Entry| {
            let ext = entry.path.extension().filter(|_| self.sort == Sort::Type).map(|s| s.to_owned());
            let modified = entry.details.filter(|_| self.sorts_by_time()).map(|details| details.modified);
            let newest = (self.sort == Sort::Newest).then_some(std::cmp::Reverse(modified));
            (!self.mix_folders && !entry.is_folder, ext.is_none(), ext, newest, modified)
        };
        let name = |path: &MachinePath| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut keyed: Vec<_> = entries.drain(..).map(|entry| (key(entry), name(&entry.path), entry)).collect();
        keyed.sort_by(|(a, first, _), (b, second, _)| a.cmp(b).then_with(|| jolt_ui::strings::file_name_compare(first, second)));
        entries.extend(keyed.into_iter().map(|(_, _, entry)| entry));
    }

    fn sorts_by_time(&self) -> bool {
        matches!(self.sort, Sort::Newest | Sort::Oldest)
    }

    /// Whether the sizes and times of files are needed.
    pub fn needs_details(&self) -> bool {
        self.details || self.sorts_by_time()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_scope_members_and_ancestors() {
        let root = MachinePath::new("/p");
        let mut m = Model { pane: Pane::Open, ..Default::default() };
        m.set_paths(root, ["a/b.rs", "/p/a/c.rs", "/other/d"].map(MachinePathBuf::from));
        assert!(m.accepts(MachinePath::new("/p/a/b.rs"), false, false));
        assert!(m.accepts(MachinePath::new("/p/a"), true, false));
        assert!(m.accepts(MachinePath::new("/p/a/c.rs"), false, false));
        assert!(!m.accepts(MachinePath::new("/p/a/d.rs"), false, false));
        assert!(!m.accepts(MachinePath::new("/other/d"), false, false));
    }
    #[test]
    fn type_order_and_folder_grouping() {
        let root = MachinePath::new("/p");
        let folders = Folders::of_test(root, &["folder/", "b.rs", "a.txt", "B10.rs"]);
        let mut model = Model { folders, ..Default::default() };
        let order = |m: &Model| {
            let name = |entry: &Entry| entry.path.file_name().unwrap().to_string_lossy().into_owned();
            m.children(root).unwrap().into_iter().map(name).collect::<Vec<_>>()
        };
        assert_eq!(order(&model), ["folder", "a.txt", "b.rs", "B10.rs"]);
        model.sort = Sort::Type;
        assert_eq!(order(&model), ["folder", "b.rs", "B10.rs", "a.txt"]);
        model.sort = Sort::Name;
        model.mix_folders = true;
        assert_eq!(order(&model), ["a.txt", "b.rs", "B10.rs", "folder"]);
    }

    #[test]
    fn deepest_source_root_wins() {
        let mut m =
            Model { pane: Pane::Production, sources: vec![("/p/src".into(), false), ("/p/src/test".into(), true)], ..Default::default() };
        assert!(m.accepts(MachinePath::new("/p/src/lib"), false, false));
        assert!(!m.accepts(MachinePath::new("/p/src/test/file"), false, false));
        m.pane = Pane::Tests;
        assert!(m.accepts(MachinePath::new("/p/src"), true, false));
        assert!(m.accepts(MachinePath::new("/p/src/test/file"), false, false));
        assert!(!m.accepts(MachinePath::new("/p/src/lib"), false, false));
    }
}
