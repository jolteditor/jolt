//! Makes the update feeds' keys, and the feed of a release. `docs/distribution.md` tells how both are used.
//!
//! - `cargo run -p jolt-update --example release -- key FILE` makes a key: the secret half goes to FILE, and the public one,
//!   for `src/feed.rs`, is printed.
//! - `cargo run -p jolt-update --example release -- feed PACKAGES ADDRESS DATE NOTES COMMIT OUT` writes `stable.json`, for the
//!   updater, and `stable.txt`, for the install scripts, to the folder OUT, or those of canary. PACKAGES is the folder with
//!   the release's packages, ADDRESS where they can be downloaded, and NOTES a file with what is new. The secret key is in
//!   the variable `JOLT_FEED_KEY`. With `--trial` at the end, it can be any key.
//! - `verify-canary FILE` checks the signature with the same keys as installed copies.

#[path = "../tests/support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use jolt_update::feed::{Feed, File, Signed};
use jolt_update::{Channel, Source};
use minisign::{KeyPair, PublicKey, SecretKeyBox};
use semver::Version;
use sha2::{Digest as _, Sha256};

/// What the updater takes on each system, by the end of the file's name.
const PACKAGES: [(&str, &str); 5] = [
    ("linux-aarch64", ".tar.gz"),
    ("linux-x86_64", ".tar.gz"),
    ("macos-aarch64", ".tar.gz"),
    ("windows-aarch64", ".exe"),
    ("windows-x86_64", ".exe"),
];

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    match &*arguments.iter().map(String::as_str).collect::<Vec<_>>() {
        ["key", file] => make_key(Path::new(file)),
        ["verify-canary", file] => Source::built_in(Channel::Canary).verify(&serde_json::from_slice(&fs::read(file)?)?),
        ["feed", packages, address, date, notes, commit, out] => make_feed(packages, address, date, notes, commit, out, false),
        ["feed", packages, address, date, notes, commit, out, "--trial"] => make_feed(packages, address, date, notes, commit, out, true),
        _ => bail!("expected: key FILE, verify-canary FILE, or feed PACKAGES ADDRESS DATE NOTES COMMIT OUT [--trial]"),
    }
}

fn make_key(file: &Path) -> Result<()> {
    let key = support::key();
    let mut options = fs::OpenOptions::new();
    // Never over another key: copies of Jolt may depend on it.
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.open(file).with_context(|| format!("Cannot make {}", file.display()))?;
    out.write_all(key.sk.to_box(Some("Jolt update feed: secret key"))?.into_string().as_bytes())?;
    println!("{}", key.pk.to_base64());
    Ok(())
}

fn make_feed(packages: &str, address: &str, date: &str, notes: &str, commit: &str, out: &str, trial: bool) -> Result<()> {
    let is_date = date.len() == 10 && date.bytes().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == b'-' } else { c.is_ascii_digit() });
    ensure!(is_date, "{date} is not a date such as 2027-01-05");
    ensure!(matches!(commit.len(), 40 | 64) && commit.bytes().all(|c| c.is_ascii_hexdigit()), "{commit} is not a commit");
    ensure!(address.starts_with("https://"), "The updater only takes packages from https addresses, not from {address}");
    let (version, files) = find_packages(Path::new(packages), address.trim_end_matches('/'))?;
    let channel = Channel::of(&version);
    // Without a channel of its own, a beta would go to everyone who has the stable version.
    ensure!(version.pre.is_empty() || channel == Channel::Canary, "{version} is neither a stable version nor a canary one");
    let notes = fs::read_to_string(notes).with_context(|| format!("Cannot read {notes}"))?;

    let secret = std::env::var("JOLT_FEED_KEY").context("JOLT_FEED_KEY has the secret key")?;
    let sk = SecretKeyBox::from_string(&secret)?.into_unencrypted_secret_key()?;
    let key = KeyPair { pk: PublicKey::from_secret_key(&sk)?, sk };
    // Copies of Jolt would refuse the feed, and there is no telling them.
    let known = Source::built_in(channel).keys.contains(&key.pk.to_base64());
    ensure!(known || trial, "This Jolt does not know the key: its public half is not among the {channel} ones in src/feed.rs");

    let list: String = files.iter().map(|(platform, file)| format!("{platform} {} {}\n", file.sha256, file.url)).collect();
    let feed = Feed { channel, version, date: date.into(), commit: commit.into(), notes: notes.trim().into(), files };
    fs::create_dir_all(out)?;
    let place = Path::new(out).join(format!("{channel}.json"));
    if place.exists() {
        let offered: Feed = serde_json::from_str(&serde_json::from_slice::<Signed>(&fs::read(&place)?)?.feed)?;
        ensure!(offered.version <= feed.version, "Jolt {} is offered already, which is newer than {}", offered.version, feed.version);
    }
    fs::write(place, support::signed(&feed, &key))?;
    fs::write(Path::new(out).join(format!("{channel}.txt")), &list)?;
    print!("{channel} {}, {date}\n{list}", feed.version);
    Ok(())
}

/// The version is in the files' names, `jolt-0.1.0-macos-aarch64.tar.gz`. All systems have to be there, with the same one.
fn find_packages(folder: &Path, address: &str) -> Result<(Version, BTreeMap<String, File>)> {
    let names: Vec<_> = fs::read_dir(folder)
        .with_context(|| format!("Cannot read {}", folder.display()))?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_>>()?;
    let (mut version, mut files) = (None, BTreeMap::new());
    for (platform, extension) in PACKAGES {
        let end = format!("-{platform}{extension}");
        let found: Vec<_> = names.iter().filter_map(|name| Some((name, name.strip_prefix("jolt-")?.strip_suffix(&end)?))).collect();
        let [(name, its_version)] = found[..] else { bail!("{} packages for {platform} instead of one", found.len()) };
        let its_version: Version = its_version.parse().with_context(|| format!("{name} has no version"))?;
        if let Some(other) = version.replace(its_version.clone())
            && other != its_version
        {
            bail!("The packages are of both {other} and {its_version}");
        }
        let package = fs::read(folder.join(name))?;
        ensure!(!package.is_empty(), "{name} is empty");
        let sha256 = Sha256::digest(&package).iter().map(|byte| format!("{byte:02x}")).collect();
        files.insert(platform.to_owned(), File { url: format!("{address}/{name}"), size: package.len() as u64, sha256 });
    }
    Ok((version.context("no packages")?, files))
}
