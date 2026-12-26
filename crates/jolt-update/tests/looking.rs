//! Which updates are taken, and which packages.

mod support;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use jolt_update::feed::{Feed, Signed, platform};
use jolt_update::{Channel, Source, Update, Updater, Updates};
use support::{Server, key, sign, signed};
use tempfile::TempDir;

struct Jolt {
    folder: TempDir,
    updater: Updater,
}

fn jolt(version: &str, source: Source) -> Jolt {
    let folder = tempfile::tempdir().unwrap();
    let mac = cfg!(target_os = "macos");
    let program = folder.path().join(if mac { "Jolt.app/Contents/MacOS/jolt" } else { "Jolt/jolt" });
    let record = folder.path().join(if mac { "Jolt.app/Contents/Resources/install.json" } else { "Jolt/install.json" });
    for (file, text) in [(&program, ""), (&record, r#"{ "updates": "self" }"#)] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let Updates::Itself(install) = Updates::of(&program) else { panic!("no install") };
    let updater = Updater::new(install, version.parse().unwrap(), source, folder.path().join("caches")).unwrap();
    Jolt { folder, updater }
}

fn offered(jolt: &Jolt) -> Option<String> {
    jolt.updater.check().unwrap().map(|update| update.version.to_string())
}

#[test]
fn newer_versions_are_offered() {
    let (server, key) = (Server::start(), key());
    server.offer("0.2.0", b"package", &key);
    for (version, offer) in [("0.1.9", true), ("0.2.0-beta.1", true), ("0.2.0", false), ("0.2.0+local", false), ("0.10.0", false)] {
        assert_eq!(offered(&jolt(version, server.source(&[&key]))).is_some(), offer, "{version}");
    }
    let update = jolt("0.1.0", server.source(&[&key])).updater.check().unwrap().unwrap();
    assert_eq!((update.date.as_str(), update.notes.as_str(), update.size()), ("2027-01-05", "New things", 7));

    let feed = Feed { files: Default::default(), ..server.feed("0.2.0", b"") };
    server.serve("/stable.json", signed(&feed, &key));
    assert_eq!(offered(&jolt("0.1.0", server.source(&[&key]))), None, "nothing for {}", platform());
}

#[test]
fn channels_stay_apart() {
    let (server, key) = (Server::start(), key());
    let canary = Feed { channel: Channel::Canary, ..server.feed("0.2.0-canary.142", b"") };
    server.serve("/stable.json", signed(&canary, &key));
    assert_eq!(offered(&jolt("0.2.0-canary.99", server.source(&[&key]))).as_deref(), Some("0.2.0-canary.142"));
    assert_eq!(offered(&jolt("0.2.0-canary.142", server.source(&[&key]))), None);
    // A stable Jolt that is given the canary feed, and a feed that says it is the other one.
    assert!(jolt("0.1.0", server.source(&[&key])).updater.check().is_err());
    server.serve("/stable.json", signed(&Feed { channel: Channel::Stable, ..canary }, &key));
    assert!(jolt("0.1.0", server.source(&[&key])).updater.check().is_err());
}

#[test]
fn only_signed_feeds_are_read() {
    let (server, own, spare, other) = (Server::start(), key(), key(), key());
    let refused = |jolt: &Jolt| jolt.updater.check().unwrap_err().to_string();
    let jolt = jolt("0.1.0", server.source(&[&own, &spare]));
    for key in [&own, &spare] {
        server.offer("0.2.0", b"package", key);
        assert_eq!(offered(&jolt).as_deref(), Some("0.2.0"));
    }
    let unsigned = "The update feed is not signed by Jolt's developers";
    server.offer("0.2.0", b"package", &other);
    assert_eq!(refused(&jolt), unsigned);

    let feed = serde_json::to_string(&server.feed("0.2.0", b"package")).unwrap();
    let signature = sign(&feed, &own);
    let changed = Signed { feed: feed.replace("0.2.0", "0.3.0"), signature };
    server.serve("/stable.json", serde_json::to_vec(&changed).unwrap());
    assert_eq!(refused(&jolt), unsigned);
    server.serve("/stable.json", feed);
    assert_eq!(refused(&jolt), "Not an update feed");
    server.serve("/stable.json", serde_json::to_vec(&Signed { feed: String::new(), signature: String::new() }).unwrap());
    assert_eq!(refused(&jolt), "Cannot read the update feed's signature");
}

#[test]
fn released_versions_know_their_keys() {
    let [stable, canary] = [Channel::Stable, Channel::Canary].map(|channel| Source::built_in(channel).keys);
    for key in stable.iter().chain(&canary) {
        assert_eq!(minisign::PublicKey::from_base64(key).unwrap().algorithm(), minisign::KeyAlgorithm::SlhDsa, "{key}");
    }
    let shared: Vec<_> = stable.iter().filter(|key| canary.contains(key)).collect();
    assert_eq!((stable.len(), canary.len(), shared), (2, 2, vec![&stable[1]]), "only the spare is for both");
}

fn files(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .flat_map(|entry| if entry.path().is_dir() { files(&entry.path()) } else { vec![entry.file_name().into_string().unwrap()] })
        .collect()
}

#[test]
fn packages_are_checked() {
    let (server, key) = (Server::start(), key());
    let package = vec![7; 300_000];
    server.offer("0.2.0", &package, &key);
    let jolt = jolt("0.1.0", server.source(&[&key]));
    let update = jolt.updater.check().unwrap().unwrap();
    let packages = || files(&jolt.folder.path().join("caches")).into_iter().filter(|name| !name.ends_with(".lock")).collect::<Vec<_>>();
    let download = |update: &Update| {
        let mut heard = Vec::new();
        let result = jolt.updater.download(update, |size| heard.push(size), &AtomicBool::new(false));
        result.map(|package| (package.version.to_string(), heard)).map_err(|error| error.to_string())
    };

    let refused =
        [(&package[1..], "The update has 299999 bytes, not 300000"), (&[8; 300_000], "The update is not the file that was released")];
    for (wrong, message) in refused {
        server.serve("/package", wrong);
        assert_eq!(download(&update).unwrap_err(), message);
        assert_eq!(packages(), [""; 0]);
    }
    server.serve("/package", [&package[..], b"more"].concat());
    assert!(download(&update).is_err());
    assert_eq!(packages(), [""; 0]);

    server.serve("/package", &*package);
    let cancelled = AtomicBool::new(false);
    let result = jolt.updater.download(&update, |_| cancelled.store(true, Ordering::Relaxed), &cancelled);
    assert_eq!(result.err().unwrap().to_string(), "The download was cancelled");
    assert_eq!(packages(), [""; 0]);

    let (version, heard) = download(&update).unwrap();
    assert_eq!((version.as_str(), heard.last()), ("0.2.0", Some(&300_000)));
    assert!(heard.is_sorted() && heard.len() > 1);
    assert_eq!(packages().len(), 1);
    // It is there now, so it isn't fetched again.
    server.serve("/package", "gone");
    assert_eq!(download(&update).unwrap().1, [300_000]);
}

#[test]
fn an_update_has_the_install_for_itself() {
    let (server, key) = (Server::start(), key());
    server.offer("0.2.0", b"package", &key);
    let jolt = jolt("0.1.0", server.source(&[&key]));
    let update = jolt.updater.check().unwrap().unwrap();
    let download = || jolt.updater.download(&update, |_| {}, &AtomicBool::new(false));
    let package = download().unwrap();
    // Neither a second one nor cleaning up after an earlier one may get in between.
    assert_eq!(jolt.updater.clean_up().unwrap_err().to_string(), "Another update is under way");
    assert!(download().is_err());
    drop(package);
    jolt.updater.clean_up().unwrap();
    download().unwrap();
}
