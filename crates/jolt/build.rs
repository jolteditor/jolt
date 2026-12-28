//! Gives the executable what Windows reads from its resources: the icon and the version. The manifest is gpui's (its feature
//! `windows-manifest`), and there can only be one.
//!
//! Lists the crates in the program for the About dialog.

use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=JOLT_VERSION");
    crates();
    #[cfg(windows)]
    resources();
}

/// Writes `crates.txt`: a line for each crate in the program and in its plugins, with its name, version, license and repository,
/// a tab between them. What is only for building isn't in it, as in `packaging/about.toml`.
fn crates() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let plugins = root.join("plugins");
    let target = std::env::var("TARGET").unwrap();
    let mut crates = std::collections::BTreeSet::new();
    let trees = [(root.as_path(), vec!["--package", "jolt", "--target", &target]), (&plugins, vec!["--target", "wasm32-unknown-unknown"])];
    for (folder, arguments) in trees {
        println!("cargo::rerun-if-changed={}", folder.join("Cargo.lock").display());
        let output = Command::new(std::env::var_os("CARGO").unwrap())
            .current_dir(folder)
            // Not in colors, which CARGO_TERM_COLOR may ask for.
            .args(["tree", "--locked", "--color", "never", "--edges", "normal", "--prefix", "none", "--format", "{p}\t{l}\t{r}"])
            .args(arguments)
            // rust-analyzer builds with a copy of the outer workspace's lock file.
            .env_remove("CARGO_RESOLVER_LOCKFILE_PATH")
            .output()
            .expect("cargo runs");
        assert!(output.status.success(), "cargo tree failed: {}", String::from_utf8_lossy(&output.stderr));
        crates.extend(String::from_utf8(output.stdout).unwrap().lines().filter_map(listed));
    }
    let crates: String = crates.into_iter().map(|line| line + "\n").collect();
    std::fs::write(Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("crates.txt"), crates).unwrap();
}

/// A crate from a line such as "serde_derive v1.0.2 (proc-macro)", its license and its repository; none for one of Jolt's own.
fn listed(line: &str) -> Option<String> {
    // It is the second time in the tree.
    let line = line.strip_suffix(" (*)").unwrap_or(line);
    let [package, license, repository] = line.split('\t').collect::<Vec<_>>().try_into().ok()?;
    let mut words = package.split(' ');
    let (name, version) = (words.next()?, words.next()?.strip_prefix('v')?);
    let is_own = name == "jolt" || name.starts_with("jolt-") || name.starts_with("jolt_");
    (!is_own).then(|| format!("{name}\t{version}\t{license}\t{repository}"))
}

#[cfg(windows)]
fn resources() {
    let version = std::env::var("JOLT_VERSION").unwrap_or_else(|_| std::env::var("CARGO_PKG_VERSION").unwrap());
    let (name, icon) = if version.contains("-canary") { ("Jolt Canary", "jolt-canary") } else { ("Jolt", "jolt") };
    let icon = format!("../../packaging/icon/{icon}.ico");
    println!("cargo::rerun-if-changed={icon}");
    let mut resource = winresource::WindowsResource::new();
    // gpui takes the windows' icon from the resource 1.
    resource.set_icon_with_id(&icon, "1");
    // Task Manager and the like show the description as the name.
    resource.set("ProductName", name).set("FileDescription", name);
    resource.set("ProductVersion", &version).set("FileVersion", &version);
    resource.compile().expect("the resources compile");
}
