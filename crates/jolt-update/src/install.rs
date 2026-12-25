// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-impl/src/com/intellij/openapi/updateSettings/impl/ExternalUpdateManager.java (`sandbox`; the rest is new).

//! Where Jolt is installed, and who updates it.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::Deserialize;

/// Beside the program; in a macOS app, in its `Resources`.
const RECORD: &str = "install.json";

/// Who updates an install, which its package tells in a file.
#[derive(Clone, Debug, PartialEq)]
pub enum Updates {
    /// Jolt does.
    Itself(Install),
    /// Another program does, with this command if it is known.
    By { manager: String, command: Option<String> },
    /// Nothing tells: a build from source, or a package made by others.
    Unknown,
}

/// What an update replaces.
#[derive(Clone, Debug, PartialEq)]
pub struct Install {
    /// The macOS app, or the folder with the program.
    pub(crate) root: PathBuf,
    /// The program's path in it.
    pub(crate) program: PathBuf,
}

#[derive(Deserialize)]
#[serde(tag = "updates", rename_all = "lowercase")]
enum Record {
    #[serde(rename = "self")]
    Itself,
    External {
        manager: String,
        command: Option<String>,
    },
}

impl Updates {
    pub fn of_running() -> Self {
        if let Some(manager) = sandbox() {
            return Self::By { manager: manager.to_owned(), command: None };
        }
        // Without links, such as one in `/usr/bin`.
        let program = std::env::current_exe().and_then(dunce::canonicalize);
        program.map_or(Self::Unknown, |program| Self::of(&program))
    }

    /// Who updates the install with this program.
    pub fn of(program: &Path) -> Self {
        let Some(install) = Install::of(program) else { return Self::Unknown };
        let path = install.record();
        let Ok(text) = fs::read_to_string(&path) else { return Self::Unknown };
        match serde_json::from_str(&text) {
            Ok(Record::Itself) => Self::Itself(install),
            Ok(Record::External { manager, command }) => Self::By { manager, command },
            Err(error) => {
                log::warn!("cannot read {}: {error}", path.display());
                Self::Unknown
            }
        }
    }
}

/// The sandbox that this Jolt is in, which updates it whatever its record tells.
fn sandbox() -> Option<&'static str> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let program = std::env::current_exe().unwrap_or_default();
    if program.starts_with("/snap") || program.starts_with("/var/lib/snapd/snap") {
        Some("Snap")
    } else {
        std::env::var_os("FLATPAK_ID").map(|_| "Flatpak")
    }
}

impl Install {
    fn of(program: &Path) -> Option<Self> {
        let folder = program.parent()?;
        let root = if cfg!(target_os = "macos") {
            // `Jolt.app/Contents/MacOS/jolt`.
            let app = folder.parent()?.parent()?;
            (folder.ends_with("Contents/MacOS") && app.extension()? == "app").then_some(app)?
        } else {
            folder
        };
        Some(Self { root: root.to_owned(), program: program.strip_prefix(root).ok()?.to_owned() })
    }

    fn record(&self) -> PathBuf {
        if cfg!(target_os = "macos") { self.root.join("Contents/Resources").join(RECORD) } else { self.program().with_file_name(RECORD) }
    }

    pub(crate) fn program(&self) -> PathBuf {
        self.root.join(&self.program)
    }

    /// The same install, at another place.
    #[cfg(not(windows))]
    pub(crate) fn at(&self, root: &Path) -> Self {
        Self { root: root.to_owned(), program: self.program.clone() }
    }

    /// Whether the user may change the install: another user or an administrator may have made it.
    pub(crate) fn check_writable(&self) -> Result<()> {
        // Windows changes files in the folder, the others swap the folder for another one beside it.
        let folders = if cfg!(windows) { [Some(&*self.root), None] } else { [Some(&*self.root), self.root.parent()] };
        for folder in folders.into_iter().flatten() {
            tempfile::Builder::new()
                .prefix(crate::replace::PREFIX)
                .tempfile_in(folder)
                .with_context(|| format!("Jolt cannot change its own folder, {}", folder.display()))?;
        }
        Ok(())
    }

    /// The command that starts it. An app on macOS has to be opened by the system: started by another program, it would
    /// have that program's access to folders, the microphone and so on instead of its own.
    pub(crate) fn command(&self, arguments: Vec<OsString>) -> Vec<OsString> {
        let mut command: Vec<OsString> = if cfg!(target_os = "macos") {
            // A new instance, and `open` stays until it quits.
            [crate::helper::OPEN.into(), "-n".into(), "-W".into(), "-a".into(), self.root.clone().into(), "--args".into()].into()
        } else {
            [self.program().into()].into()
        };
        command.extend(arguments);
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(record: Option<&str>) -> (tempfile::TempDir, Updates) {
        let folder = tempfile::tempdir().unwrap();
        let mac = cfg!(target_os = "macos");
        let program = folder.path().join(if mac { "Jolt.app/Contents/MacOS/jolt" } else { "Jolt/jolt" });
        let path = folder.path().join(if mac { "Jolt.app/Contents/Resources/install.json" } else { "Jolt/install.json" });
        for file in [&program, &path] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
        }
        fs::write(&program, "").unwrap();
        if let Some(record) = record {
            fs::write(path, record).unwrap();
        }
        let updates = Updates::of(&program);
        (folder, updates)
    }

    #[test]
    fn the_record_tells_who_updates() {
        let (folder, updates) = installed(Some(r#"{ "updates": "self" }"#));
        let Updates::Itself(install) = updates else { panic!("{updates:?}") };
        assert_eq!(install.root, folder.path().join(if cfg!(target_os = "macos") { "Jolt.app" } else { "Jolt" }));
        assert!(install.program().is_file());
        install.check_writable().unwrap();

        let by = |command: Option<&str>| Updates::By { manager: "apt".into(), command: command.map(str::to_owned) };
        let record = r#"{ "updates": "external", "manager": "apt", "command": "sudo apt install jolt" }"#;
        assert_eq!(installed(Some(record)).1, by(Some("sudo apt install jolt")));
        assert_eq!(installed(Some(r#"{ "updates": "external", "manager": "apt" }"#)).1, by(None));
    }

    #[test]
    fn nothing_else_updates_itself() {
        for record in [None, Some(""), Some("{}"), Some(r#"{ "updates": "someone" }"#), Some(r#"{ "updates": "external" }"#)] {
            assert_eq!(installed(record).1, Updates::Unknown, "{record:?}");
        }
        assert_eq!(Updates::of(Path::new("jolt")), Updates::Unknown);
    }
}
