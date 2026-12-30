// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/projectView/actions/UnmarkRootAction.java
// - platform/analysis-api/src/com/intellij/psi/search/scope/ProjectProductionScope.java
// - platform/analysis-api/src/com/intellij/psi/search/scope/TestsScope.java

//! The files that describe the modules of a project: which folders have its sources, and which it excludes.

use std::path::{Path, PathBuf};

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

/// The folders that the project's modules name.
#[derive(Debug, Default)]
pub struct Folders {
    /// With whether it has tests.
    pub sources: Vec<(PathBuf, bool)>,
    pub excluded: Vec<PathBuf>,
}

/// `ProjectProductionScope` and `TestsScope` go by the source roots of the module index. Jolt has none, so this reads the
/// declarations of the folders in the project.
pub fn read(root: &Path) -> Folders {
    let mut folders = Folders::default();
    for file in module_files(root) {
        let Ok(xml) = std::fs::read_to_string(&file) else { continue };
        let Ok(doc) = roxmltree::Document::parse(&xml) else { continue };
        let dir = file.parent().unwrap_or(root);
        for node in doc.descendants().filter(|node| node.has_tag_name("sourceFolder") || node.has_tag_name("excludeFolder")) {
            let Some(path) = folder_of(&node, root, dir) else { continue };
            if node.has_tag_name("excludeFolder") {
                folders.excluded.push(path);
            } else {
                let is_test = node.attribute("isTestSource") == Some("true") || node.attribute("type") == Some("java-test-resource");
                folders.sources.push((path, is_test));
            }
        }
    }
    folders
}

/// Whether a change of this file can change what the modules name.
pub fn is_one(path: &Path, root: &Path) -> bool {
    let is_place = |folder: &Path| folder == root || folder == root.join(".idea");
    path == root.join(".idea") || path.extension().is_some_and(|extension| extension == "iml") && path.parent().is_some_and(is_place)
}

/// `UnmarkRootAction.modifyRoots`: takes the folder's `excludeFolder` out of its module's file.
pub fn remove_exclude_folder(root: &Path, folder: &Path) -> std::io::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
