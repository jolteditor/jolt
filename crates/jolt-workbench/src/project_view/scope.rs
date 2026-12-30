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
// - platform/lang-impl/src/com/intellij/ide/projectView/actions/UnmarkRootAction.java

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
    pub exclusions: std::sync::Arc<Exclusions>,
    pub paths: HashSet<PathBuf>,
    pub sort: Sort,
    pub mix_folders: bool,
    pub hide_excluded: bool,
    pub details: bool,
    pub compact: bool,
    pub hide_scratches: bool,
    /// The files listed below the scratch files, in their own window.
    pub opened: Vec<PathBuf>,
    pub disable_nesting: bool,
    pub rules: presentation::Rules,
}

/// The folder in the project a `sourceFolder` or an `excludeFolder` names.
fn folder_of(node: &roxmltree::Node, root: &Path, dir: &Path) -> Option<PathBuf> {
    let url = node.attribute("url")?.strip_prefix("file://")?;
    // `PathMacroUtil.getModuleDir`: a module's file in `.idea` belongs to the folder around it.
    let dir = if dir.file_name().is_some_and(|name| name == ".idea") { dir.parent()? } else { dir };
    let path = PathBuf::from(url.replace("$MODULE_DIR$", &dir.to_string_lossy()).replace("$PROJECT_DIR$", &root.to_string_lossy()));
    dunce::canonicalize(path).ok().filter(|path| path.starts_with(root))
}

/// The files that describe the project's modules.
fn module_files(root: &Path) -> impl Iterator<Item = PathBuf> {
    let entries = [root.to_owned(), root.join(".idea")].into_iter().flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten());
    entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|file| file.extension().is_some_and(|ext| ext == "iml"))
}

/// `UnmarkRootAction.modifyRoots`: takes the folder's `excludeFolder` out of its module's file.
pub(crate) fn remove_exclude_folder(root: &Path, folder: &Path) -> std::io::Result<()> {
    for file in module_files(root) {
        let xml = std::fs::read_to_string(&file)?;
        if let Some(without) = without_exclude_folder(&xml, root, file.parent().unwrap(), folder) {
            return std::fs::write(&file, without);
        }
    }
    Ok(())
}

fn without_exclude_folder(xml: &str, root: &Path, dir: &Path, folder: &Path) -> Option<String> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let node = doc.descendants().find(|n| n.has_tag_name("excludeFolder") && folder_of(n, root, dir).as_deref() == Some(folder))?;
    let range = node.range();
    // With its line's indent.
    let before = xml[..range.start].trim_end();
    let after = &xml[range.end..];
    // An element left empty closes itself, as IntelliJ writes it.
    match (before.strip_suffix('>'), after.trim_start().strip_prefix("</content>")) {
        (Some(open), Some(rest)) if node.prev_sibling_element().is_none() => Some(format!("{open} />{rest}")),
        _ => Some(format!("{before}{after}")),
    }
}

impl Model {
    // ProjectProductionScope and TestsScope use indexed source roots. Until Jolt
    // has a module index, read local sourceFolder and excludeFolder declarations.
    pub fn read(root: &Path) -> Self {
        let mut model = Self::default();
        let mut excluded = Vec::new();
        for file in module_files(root) {
            let Ok(xml) = std::fs::read_to_string(&file) else { continue };
            model.add_module(root, file.parent().unwrap(), &xml, &mut excluded);
        }
        model.exclusions = Exclusions::new(root, excluded).into();
        model
    }
    fn add_module(&mut self, root: &Path, dir: &Path, xml: &str, excluded: &mut Vec<PathBuf>) {
        let Ok(doc) = roxmltree::Document::parse(xml) else { return };
        for n in doc.descendants().filter(|n| n.has_tag_name("sourceFolder") || n.has_tag_name("excludeFolder")) {
            let Some(path) = folder_of(&n, root, dir) else { continue };
            if n.has_tag_name("excludeFolder") {
                excluded.push(path)
            } else {
                self.sources.push((path, n.attribute("isTestSource") == Some("true") || n.attribute("type") == Some("java-test-resource")))
            }
        }
    }
    pub fn accepts(&self, path: &Path, dir: bool) -> bool {
        if self.exclusions.is_in_worktree(path) {
            return false;
        }
        if (self.hide_excluded || !matches!(self.pane, Pane::Project | Pane::Open | Pane::Changed | Pane::Scratches))
            && self.exclusions.is_excluded(path, dir)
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
    /// Whether a folder has nothing to show.
    pub fn is_empty(&self, folder: &Path) -> bool {
        !entries(folder).any(|(path, is_dir)| self.accepts(&path, is_dir))
    }

    pub fn children(&self, path: &Path) -> Vec<(PathBuf, bool)> {
        let mut entries = list_dir(path);
        entries.retain(|(p, d)| self.accepts(p, *d));
        self.sort(&mut entries);
        entries
    }

    /// `GroupByTypeComparator`: in the order the view sorts by, then by name (`FileNameComparator`).
    pub fn sort(&self, entries: &mut Vec<(PathBuf, bool)>) {
        let key = |(path, dir): &(PathBuf, bool)| {
            let ext = path.extension().filter(|_| self.sort == Sort::Type).map(|s| s.to_owned());
            let modified =
                if matches!(self.sort, Sort::Newest | Sort::Oldest) { path.metadata().and_then(|m| m.modified()).ok() } else { None };
            (!self.mix_folders && !dir, ext.is_none(), ext, (self.sort == Sort::Newest).then_some(std::cmp::Reverse(modified)), modified)
        };
        let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut keyed: Vec<_> = entries.drain(..).map(|entry| (key(&entry), name(&entry.0), entry)).collect();
        keyed.sort_by(|(a, first, _), (b, second, _)| a.cmp(b).then_with(|| jolt_ui::strings::file_name_compare(first, second)));
        entries.extend(keyed.into_iter().map(|(_, _, entry)| entry));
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
        for file in ["b.rs", "a.txt", "B10.rs"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        let mut model = Model::default();
        let order = |m: &Model| {
            m.children(&root).into_iter().map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        assert_eq!(order(&model), ["folder", "a.txt", "b.rs", "B10.rs"]);
        model.sort = Sort::Type;
        assert_eq!(order(&model), ["folder", "b.rs", "B10.rs", "a.txt"]);
        model.sort = Sort::Name;
        model.mix_folders = true;
        assert_eq!(order(&model), ["a.txt", "b.rs", "B10.rs", "folder"]);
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

    #[test]
    fn cancelling_takes_the_exclude_folder_out() {
        let root = dunce::canonicalize(std::env::temp_dir()).unwrap().join(format!("jolt-iml-{}", std::process::id()));
        std::fs::create_dir_all(root.join("out")).unwrap();
        let exclude = "      <excludeFolder url=\"file://$MODULE_DIR$/out\" />\n";
        let content = |inside: &str| format!("<module>\n    <content url=\"file://$MODULE_DIR$\">\n{inside}    </content>\n</module>");
        let source = "      <sourceFolder url=\"file://$MODULE_DIR$/src\" />\n";
        let without = |inside: String| without_exclude_folder(&content(&inside), &root, &root, &root.join("out"));
        assert_eq!(without(format!("{source}{exclude}")).unwrap(), content(source));
        assert_eq!(without(exclude.into()).unwrap(), "<module>\n    <content url=\"file://$MODULE_DIR$\" />\n</module>");
        assert_eq!(without(source.into()), None);
        assert!(without_exclude_folder(&content(exclude), &root, &root.join(".idea"), &root.join("out")).is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
