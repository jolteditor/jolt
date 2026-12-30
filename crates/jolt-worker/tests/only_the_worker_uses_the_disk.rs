//! The files and programs of projects are only for their worker, which may be on another computer. So the crates of the UI neither use
//! the disk nor start programs, but for what is Jolt's own or the user's computer's.

use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;

const CRATES: [&str; 4] = ["jolt-workbench", "jolt-ui", "jolt-editor", "jolt-lsp"];

/// The files that may, and what for.
const EXCEPTIONS: [(&str, &str); 10] = [
    ("jolt-workbench/src/editor_area/storage.rs", "the recovery files"),
    ("jolt-workbench/src/external_files.rs", "what the user opens from outside Jolt"),
    ("jolt-workbench/src/language_service_widget.rs", "a server's error output, in a temporary file of Jolt's"),
    ("jolt-workbench/src/lib.rs", "what the debug port is given in files"),
    ("jolt-workbench/src/scratches.rs", "the folder for scratch files, before its worker has it"),
    ("jolt-ui/src/files.rs", "fields of an app that has no worker, such as the gallery"),
    ("jolt-ui/src/user_icon.rs", "the user's picture"),
    ("jolt-ui/src/window_header.rs", "the desktop's settings for windows"),
    ("jolt-lsp/src/process.rs", "the worker's part of the crate"),
    ("jolt-lsp/src/watched_files.rs", "the worker's part of the crate"),
];

fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

/// The lines without comments and what is only for tests, with their numbers from 1.
fn lines(text: &str) -> Vec<(usize, &str)> {
    let mut lines = text.lines().enumerate().map(|(index, line)| (index + 1, line));
    let mut found = Vec::new();
    while let Some((number, line)) = lines.next() {
        if line != "#[cfg(test)]" {
            found.push((number, line.split("//").next().unwrap_or_default()));
            continue;
        }
        let item = lines.find(|(_, line)| !line.starts_with("#["));
        if item.is_some_and(|(_, item)| !item.ends_with(';') && !item.ends_with('}')) {
            lines.find(|(_, line)| *line == "}");
        }
    }
    found
}

#[test]
fn the_ui_has_no_files_and_programs_of_projects() {
    let uses = [
        r"\bfs::",
        r"\bstd::(fs\b|\{.*\bfs\b)",
        r"\bFile::(open|create)",
        r"\.(exists|try_exists|is_dir|is_symlink|read_dir|canonicalize|metadata|symlink_metadata)\(\)",
        r"\bcanonicalize\(",
        r"\bpath\.is_file\(\)",
        r"\bprocess::(Command\b|\{.*\bCommand\b)",
    ];
    let uses = Regex::new(&uses.join("|")).unwrap();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let (mut wrong, mut unused) = (Vec::new(), EXCEPTIONS.map(|(file, _)| file).to_vec());
    for name in CRATES {
        let mut files = Vec::new();
        sources(&crates.join(name).join("src"), &mut files);
        assert!(!files.is_empty(), "{name}");
        for file in files {
            let text = fs::read_to_string(&file).unwrap();
            let is_test = file.file_stem().is_some_and(|name| name == "tests" || name == "test_support");
            let file = file.strip_prefix(crates).unwrap().to_str().unwrap().replace('\\', "/");
            let found: Vec<_> = lines(&text).into_iter().filter(|(_, line)| uses.is_match(line)).collect();
            if is_test || found.is_empty() {
                continue;
            }
            match unused.iter().position(|exception| *exception == file) {
                Some(index) => drop(unused.remove(index)),
                None => wrong.extend(found.into_iter().map(|(number, line)| format!("{file}:{number}: {}", line.trim()))),
            }
        }
    }
    assert!(wrong.is_empty(), "these are for the worker, see docs/remote.md:\n{}", wrong.join("\n"));
    assert!(unused.is_empty(), "no exceptions any more: {unused:?}");
}
