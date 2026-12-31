//! Folders anywhere on the computer, for the user to choose one, and the computer itself.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use jolt_protocol::{BrowsedFolder, FolderInside, MachineDescription, MachinePath, WorkerPath};

use crate::path_buf;

/// How many folders of the user's home folder are looked into for repositories.
const MOST_SEARCHED: usize = 200;
const REPOSITORY_FOLDERS: usize = 8;

/// The folders in a folder, by name.
pub fn list(folder: &WorkerPath) -> BrowsedFolder {
    match inside(&path_buf(folder)) {
        Ok(folders) => {
            let folder = |path: PathBuf| FolderInside {
                is_repository: is_repository(&path),
                has_folders: inside(&path).is_ok_and(|folders| folders.iter().any(|folder| !is_hidden(folder))),
                is_hidden: is_hidden(&path),
                path: told(&path),
            };
            BrowsedFolder { error: None, folders: folders.into_iter().map(folder).collect() }
        }
        Err(error) => BrowsedFolder { error: Some(error.to_string()), folders: Vec::new() },
    }
}

fn told(path: &Path) -> WorkerPath {
    MachinePath::new(path).on_machine()
}

fn inside(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let is_folder = |entry: &fs::DirEntry| match entry.file_type() {
        // The type of a link is that of what it leads to.
        Ok(kind) => kind.is_dir() || (kind.is_symlink() && entry.path().is_dir()),
        Err(_) => false,
    };
    let mut folders: Vec<_> = fs::read_dir(folder)?.flatten().filter(is_folder).map(|entry| entry.path()).collect();
    folders.sort_by_cached_key(|folder| (name(folder).to_lowercase(), name(folder)));
    Ok(folders)
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn is_hidden(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 2;
        if fs::metadata(path).is_ok_and(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0) {
            return true;
        }
    }
    name(path).starts_with('.')
}

fn is_repository(folder: &Path) -> bool {
    folder.join(".git").exists()
}

/// The folders in the user's home folder that have several repositories.
pub fn with_repositories() -> Vec<WorkerPath> {
    let Some(home) = std::env::home_dir() else { return Vec::new() };
    with_repositories_in(&home).iter().map(|folder| told(folder)).collect()
}

fn with_repositories_in(home: &Path) -> Vec<PathBuf> {
    let has_several = |folder: &PathBuf| {
        let folders = inside(folder).unwrap_or_default();
        folders.iter().take(MOST_SEARCHED).filter(|folder| is_repository(folder)).nth(1).is_some()
    };
    let folders = inside(home).unwrap_or_default().into_iter().filter(|folder| !is_hidden(folder)).take(MOST_SEARCHED);
    folders.filter(has_several).take(REPOSITORY_FOLDERS).collect()
}

pub fn make(folder: &WorkerPath) -> Result<(), jolt_git::Error> {
    fs::create_dir(path_buf(folder)).map_err(|error| jolt_git::Error(error.to_string()))
}

/// The computer, and the user whom the worker runs as.
pub fn describe() -> MachineDescription {
    let variable = |names: &[&str]| names.iter().find_map(|name| std::env::var(name).ok()).unwrap_or_default();
    MachineDescription {
        user: variable(&["USER", "LOGNAME", "USERNAME"]),
        host: host(),
        system: system(),
        home: std::env::home_dir().map(|home| told(&home)),
        roots: roots().iter().map(|root| told(root)).collect(),
    }
}

#[cfg(unix)]
fn host() -> String {
    let name = rustix::system::uname().nodename().to_string_lossy().into_owned();
    name.split('.').next().unwrap_or_default().to_owned()
}

#[cfg(windows)]
fn host() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

#[cfg(unix)]
fn roots() -> Vec<PathBuf> {
    vec!["/".into()]
}

#[cfg(windows)]
fn roots() -> Vec<PathBuf> {
    ('A'..='Z').map(|drive| PathBuf::from(format!("{drive}:\\"))).filter(|drive| drive.exists()).collect()
}

/// The system with its version, such as `Ubuntu 26.04`.
fn system() -> String {
    match std::env::consts::OS {
        "macos" => "macOS".into(),
        "windows" => "Windows".into(),
        _ => {
            let read = |file: &str| fs::read_to_string(file).ok();
            let release = read("/etc/os-release").or_else(|| read("/usr/lib/os-release")).unwrap_or_default();
            release_name(&release).unwrap_or_else(|| "Linux".into())
        }
    }
}

/// `NAME` and `VERSION_ID` of an `os-release` file.
fn release_name(release: &str) -> Option<String> {
    let value = |key: &str| {
        let line = release.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('='))?;
        Some(line.trim().trim_matches(['"', '\'']).to_owned())
    };
    let name = value("NAME").filter(|name| !name.is_empty())?;
    Some(value("VERSION_ID").map_or_else(|| name.clone(), |version| format!("{name} {version}")))
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;
    use jolt_protocol::{BrowseFolders, DescribeMachine, MakeFolder};

    use super::*;
    use crate::tests::{on_worker, with_worker};

    #[test]
    fn folders_to_choose_from() {
        with_worker(|client, root| {
            for folder in ["b/.git", "a/inner/.git", "a/second/.git", "C/.hidden", ".git"] {
                fs::create_dir_all(root.join(folder)).unwrap();
            }
            fs::write(root.join("file"), "").unwrap();
            let new = on_worker(&root.join("new"));
            assert_eq!(block_on(client.ask(MakeFolder { folder: new.clone() })).unwrap(), Ok(()));
            assert!(block_on(client.ask(MakeFolder { folder: new })).unwrap().is_err());

            let folders = vec![on_worker(root), on_worker(&root.join("none"))];
            let browsed = block_on(client.ask(BrowseFolders { folders })).unwrap();
            let folder = |name: &str, is_repository, has_folders| FolderInside {
                path: on_worker(&root.join(name)),
                is_repository,
                has_folders,
                is_hidden: name.starts_with('.'),
            };
            let expected = [
                folder(".git", false, true),
                folder("a", false, true),
                folder("b", true, false),
                folder("C", false, false),
                folder("new", false, false),
            ];
            assert_eq!(browsed[0], BrowsedFolder { error: None, folders: expected.into() });
            assert!(browsed[1].error.is_some());
            assert_eq!(with_repositories_in(root), [root.join("a")]);

            let machine = block_on(client.ask(DescribeMachine {})).unwrap();
            assert!(!machine.host.is_empty() && !machine.system.is_empty() && machine.home.is_some() && !machine.roots.is_empty());
        });
    }

    #[test]
    fn the_name_of_a_system() {
        let ubuntu = "PRETTY_NAME=\"Ubuntu 26.04 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"26.04\"\nID=ubuntu\n";
        assert_eq!(release_name(ubuntu).as_deref(), Some("Ubuntu 26.04"));
        assert_eq!(release_name("NAME=Arch\n").as_deref(), Some("Arch"));
        assert_eq!(release_name(""), None);
    }
}
