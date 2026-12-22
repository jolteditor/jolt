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
    pub sources: Vec<(PathBuf, bool)>,
    pub excluded: Vec<PathBuf>,
    pub paths: HashSet<PathBuf>,
    pub sort: Sort,
    pub mix_folders: bool,
    pub hide_excluded: bool,
    pub details: bool,
    pub compact: bool,
    pub hide_scratches: bool,
    pub disable_nesting: bool,
    pub rules: presentation::Rules,
}

impl Model {
    // ProjectProductionScope and TestsScope use indexed source roots. Until Jolt
    // has a module index, read local sourceFolder and excludeFolder declarations.
    pub fn read(root: &Path) -> Self {
        let mut model = Self::default();
        for dir in [root.to_owned(), root.join(".idea")] {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let file = entry.path();
                if file.extension().is_none_or(|ext| ext != "iml") || !entry.file_type().is_ok_and(|t| t.is_file()) {
                    continue;
                }
                let Ok(xml) = std::fs::read_to_string(&file) else { continue };
                model.add_module(root, file.parent().unwrap(), &xml);
            }
        }
        model
    }
    fn add_module(&mut self, root: &Path, dir: &Path, xml: &str) {
        let Ok(doc) = roxmltree::Document::parse(xml) else { return };
        for n in doc.descendants().filter(|n| n.has_tag_name("sourceFolder") || n.has_tag_name("excludeFolder")) {
            let Some(url) = n.attribute("url").and_then(|s| s.strip_prefix("file://")) else { continue };
            let path = PathBuf::from(url.replace("$MODULE_DIR$", &dir.to_string_lossy()).replace("$PROJECT_DIR$", &root.to_string_lossy()));
            let Ok(path) = path.canonicalize() else { continue };
            if !path.starts_with(root) {
                continue;
            }
            if n.has_tag_name("excludeFolder") {
                self.excluded.push(path)
            } else {
                self.sources.push((path, n.attribute("isTestSource") == Some("true") || n.attribute("type") == Some("java-test-resource")))
            }
        }
    }
    pub fn accepts(&self, path: &Path, dir: bool) -> bool {
        if (self.hide_excluded || !matches!(self.pane, Pane::Project | Pane::Open | Pane::Changed | Pane::Scratches))
            && self.excluded.iter().any(|e| path.starts_with(e))
        {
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
    pub fn set_paths(&mut self, root: &Path, paths: impl IntoIterator<Item = PathBuf>) {
        self.paths.clear();
        for file in paths {
            let file = root.join(file);
            for path in file.ancestors().take_while(|p| p.starts_with(root)) {
                if !self.paths.insert(path.to_owned()) {
                    break;
                }
            }
        }
    }
    pub fn children(&self, path: &Path) -> Vec<(PathBuf, bool)> {
        let mut entries = list_dir(path);
        entries.retain(|(p, d)| self.accepts(p, *d));
        entries.sort_by_cached_key(|(path, dir)| {
            let ext = path.extension().filter(|_| self.sort == Sort::Type).map(|s| s.to_owned());
            let modified =
                if matches!(self.sort, Sort::Newest | Sort::Oldest) { path.metadata().and_then(|m| m.modified()).ok() } else { None };
            (
                !self.mix_folders && !dir,
                ext.is_none(),
                ext,
                (self.sort == Sort::Newest).then_some(std::cmp::Reverse(modified)),
                modified,
                path.file_name().map(|n| n.to_string_lossy().to_lowercase()),
            )
        });
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_scope_members_and_ancestors() {
        let root = Path::new("/p");
        let mut m = Model { pane: Pane::Open, ..Default::default() };
        m.set_paths(root, ["a/b.rs", "/p/a/c.rs", "/other/d"].map(PathBuf::from));
        assert!(m.accepts(Path::new("/p/a/b.rs"), false));
        assert!(m.accepts(Path::new("/p/a"), true));
        assert!(m.accepts(Path::new("/p/a/c.rs"), false));
        assert!(!m.accepts(Path::new("/p/a/d.rs"), false));
        assert!(!m.accepts(Path::new("/other/d"), false));
    }
    #[test]
    fn type_order_and_folder_grouping() {
        let root = std::env::temp_dir().join(format!("jolt-sort-{}", std::process::id()));
        std::fs::create_dir_all(root.join("folder")).unwrap();
        for file in ["b.rs", "a.txt"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        let mut model = Model::default();
        let order = |m: &Model| {
            m.children(&root).into_iter().map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        assert_eq!(order(&model), ["folder", "a.txt", "b.rs"]);
        model.sort = Sort::Type;
        assert_eq!(order(&model), ["folder", "b.rs", "a.txt"]);
        model.sort = Sort::Name;
        model.mix_folders = true;
        assert_eq!(order(&model), ["a.txt", "b.rs", "folder"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn deepest_source_root_wins() {
        let mut m =
            Model { pane: Pane::Production, sources: vec![("/p/src".into(), false), ("/p/src/test".into(), true)], ..Default::default() };
        assert!(m.accepts(Path::new("/p/src/lib"), false));
        assert!(!m.accepts(Path::new("/p/src/test/file"), false));
        m.pane = Pane::Tests;
        assert!(m.accepts(Path::new("/p/src"), true));
        assert!(m.accepts(Path::new("/p/src/test/file"), false));
        assert!(!m.accepts(Path::new("/p/src/lib"), false));
    }
}
