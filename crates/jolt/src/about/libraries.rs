// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/actions/AboutDialog.java
// (showOssInfo).

//! What Jolt is made with. The build script lists the crates; the rest is in the `NOTICE` file too.

use gpui::{App, AppContext as _, Focusable as _, Window, size};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogWrapper};
use jolt_ui::scrollbar;
use jolt_ui::software_list::{Software, SoftwareList};

use super::message;
use crate::updates;

/// `setSize`.
const SIZE: (f32, f32) = (750., 650.);

/// Lines of a name, a version, a license and a repository.
const CRATES: &str = include_str!(concat!(env!("OUT_DIR"), "/crates.txt"));

/// What isn't a crate: names, versions, licenses and where they are from.
const OTHERS: [[&str; 4]; 5] = [
    ["Inter", "3.019", "OFL-1.1", "https://github.com/rsms/inter"],
    ["IntelliJ Platform", "", "Apache-2.0", "https://github.com/JetBrains/intellij-community"],
    ["JetBrains Mono", "", "OFL-1.1", "https://github.com/JetBrains/JetBrainsMono"],
    ["Microba", "", "BSD-3-Clause", "https://microba.sourceforge.net/"],
    ["nvim-treesitter", "", "Apache-2.0", "https://github.com/nvim-treesitter/nvim-treesitter"],
];

fn software() -> Vec<Software> {
    let read = |line: [&str; 4]| {
        let [name, version, license, url] = line.map(str::to_owned);
        let url = if url.is_empty() { format!("https://crates.io/crates/{name}") } else { url };
        Software { name, version, license, url }
    };
    let crates = CRATES.lines().filter_map(|line| Some(read(line.split('\t').collect::<Vec<_>>().try_into().ok()?)));
    let mut software: Vec<_> = crates.chain(OTHERS.map(read)).collect();
    software.sort_by_cached_key(|software| software.name.to_lowercase());
    software
}

pub fn show(parent: &mut Window, cx: &mut App) {
    let list = cx.new(|cx| SoftwareList::new(&software(), cx));
    let title = message("dialog.title.third.party.software", &[updates::product(), updates::VERSION], cx);
    let (width, height) = scrollbar::scroll_pane_minimum_size(1., false);
    let options = DialogOptions {
        initial_size: Some(size(SIZE.0, SIZE.1)),
        buttons: vec![DialogButton::default("Close")],
        content_min_size: Some(size(width, height)),
        focus: Some(list.focus_handle(cx)),
        ..DialogOptions::new(title, list, size(0., 0.))
    };
    DialogWrapper::open(options, parent, |_, _| {}, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_has_a_license_and_a_link() {
        let software = software();
        for software in &software {
            assert!(!software.license.is_empty() && software.url.starts_with("http"), "{software:?}");
        }
        for name in ["gpui", "tree-sitter", "tree-sitter-python", "IntelliJ Platform"] {
            assert!(software.iter().any(|software| software.name == name), "{name} is missing");
        }
        assert!(!software.iter().any(|software| software.name.starts_with("jolt")));
    }
}
