//! Builds libghostty-vt with Zig, see docs/remote.md.

use std::env;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A folder with the library already built, as `libghostty-vt-static.a` or `ghostty-vt-static.lib`.
const LIBRARY_VARIABLE: &str = "JOLT_GHOSTTY_LIBRARY";

fn main() {
    let package = PathBuf::from(variable("CARGO_MANIFEST_DIR"));
    let (source, zig_version) = (package.join("ghostty"), package.join("../../packaging/zig-version"));
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-changed={}", zig_version.display());
    println!("cargo:rerun-if-env-changed=ZIG");
    println!("cargo:rerun-if-env-changed={LIBRARY_VARIABLE}");
    let folder = match env::var_os(LIBRARY_VARIABLE).filter(|folder| !folder.is_empty()) {
        Some(folder) => folder.into(),
        None => {
            let wanted = fs::read_to_string(&zig_version).expect("packaging/zig-version");
            built(&source, wanted.trim()).unwrap_or_else(|problem| panic!("\n\n{problem}\n\n"))
        }
    };
    println!("cargo:rustc-link-search=native={}", folder.display());
    println!("cargo:rustc-link-lib=static=ghostty-vt-static");
}

fn variable(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("Cargo sets {name}"))
}

/// The folder with the library for this target. All profiles share it, as Zig needs a minute.
fn built(source: &Path, zig_version: &str) -> Result<PathBuf, String> {
    let zig = env::var("ZIG").unwrap_or_else(|_| "zig".into());
    let target = zig_target(&variable("TARGET"))?;
    let folder = shared_folder().join("ghostty").join(target);
    fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    // Two builds of Cargo can run at once.
    let lock = File::create(folder.join("lock")).and_then(|lock| lock.lock().map(|()| lock));
    let _lock = lock.map_err(|error| format!("cannot lock {}: {error}", folder.display()))?;

    let files = ["build.zig", "build.zig.zon"];
    let mut made_from = format!("Zig {zig_version}\n{}", include_str!("build.rs"));
    for file in files {
        made_from += &fs::read_to_string(source.join(file)).expect("a file of the package");
    }
    let note = folder.join("made-from");
    if fs::read_to_string(&note).is_ok_and(|note| note == made_from) {
        return Ok(folder);
    }
    check_version(&zig, zig_version)?;
    // Zig puts the packages beside the build file.
    let work = folder.join("build");
    fs::create_dir_all(&work).expect("a folder in the target folder");
    for file in files {
        fs::copy(source.join(file), work.join(file)).expect("copied");
    }
    run(Command::new(&zig).current_dir(&work).args(["build", "--fetch"]))?;
    let package = fs::read_to_string(source.join(files[1])).expect("a file of the package");
    let hash = package.split_once(".hash = \"").and_then(|(_, rest)| rest.split_once('"')).expect("the hash of Ghostty").0;
    // The build starts programs by paths that go through this folder, and Windows allows 260 characters. The hash has 61.
    let ghostty = work.join("src");
    let _ = fs::remove_dir_all(&ghostty);
    fs::rename(work.join("zig-pkg").join(hash), &ghostty).map_err(|error| format!("{}: {error}", ghostty.display()))?;
    let mut build = Command::new(&zig);
    build.current_dir(&ghostty);
    build.args(["build", "-Demit-lib-vt=true", "-Doptimize=ReleaseFast", &format!("-Dtarget={target}")]);
    // Otherwise Ghostty asks Git, which would answer for Jolt.
    build.args(["-Dversion-string=1.4.1-dev", "-Dlib-version-string=1.0.1", "--prefix"]).arg(work.join("out"));
    run(&mut build)?;
    // Only the archive, as linkers prefer the shared library beside it.
    let (made, name) = match target.contains("windows") {
        true => ("ghostty-vt-static.lib", "ghostty-vt-static.lib"),
        false => ("libghostty-vt.a", "libghostty-vt-static.a"),
    };
    fs::copy(work.join("out/lib").join(made), folder.join(name)).map_err(|error| format!("{made}: {error}"))?;
    fs::write(&note, made_from).expect("written");
    // 300 MB. What stays doesn't matter.
    let _ = fs::remove_dir_all(&work);
    Ok(folder)
}

fn run(zig: &mut Command) -> Result<(), String> {
    match zig.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("Zig could not build libghostty-vt: {status}")),
        Err(error) => Err(format!("cannot run Zig: {error}")),
    }
}

fn check_version(zig: &str, wanted: &str) -> Result<(), String> {
    let hint = "It is on https://ziglang.org/download, and ZIG can name the program.";
    match Command::new(zig).arg("version").output() {
        Ok(output) => match String::from_utf8_lossy(&output.stdout).trim() {
            found if found == wanted => Ok(()),
            found => Err(format!("Zig {wanted} is needed for Jolt's terminal, this is {found}. {hint}")),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(format!("Zig {wanted} is needed for Jolt's terminal. {hint}")),
        Err(error) => Err(format!("cannot run {zig}: {error}")),
    }
}

/// Cargo's target folder, which it marks with a file, or that of this build if there is none.
fn shared_folder() -> PathBuf {
    let own = PathBuf::from(variable("OUT_DIR"));
    let shared = own.ancestors().find(|folder| folder.join("CACHEDIR.TAG").is_file());
    shared.map_or_else(|| own.clone(), Path::to_owned)
}

/// What Zig calls a target of Rust. With a named target, it uses no features that only this computer's processor has.
fn zig_target(target: &str) -> Result<&'static str, String> {
    Ok(match target {
        "aarch64-apple-darwin" => "aarch64-macos",
        "x86_64-apple-darwin" => "x86_64-macos",
        "aarch64-unknown-linux-gnu" => "aarch64-linux-gnu",
        "x86_64-unknown-linux-gnu" => "x86_64-linux-gnu",
        "aarch64-unknown-linux-musl" => "aarch64-linux-musl",
        "x86_64-unknown-linux-musl" => "x86_64-linux-musl",
        "aarch64-pc-windows-msvc" => "aarch64-windows-msvc",
        "x86_64-pc-windows-msvc" => "x86_64-windows-msvc",
        other => return Err(format!("Jolt's terminal has no build of libghostty-vt for {other}")),
    })
}
