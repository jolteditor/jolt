//! A server with an update on it.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use jolt_update::feed::{Feed, File, Signed, platform};
use jolt_update::{Channel, Source};
use minisign::KeyPair;
use sha2::{Digest as _, Sha256};

pub struct Server {
    pub address: String,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl Server {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let files = Arc::new(Mutex::new(HashMap::<String, Vec<u8>>::new()));
        let served = files.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
                let path = lines.next().and_then(|line| line.split(' ').nth(1).map(str::to_owned)).unwrap_or_default();
                lines.take_while(|line| !line.is_empty()).for_each(drop);
                let file = served.lock().unwrap().get(&path).cloned();
                let (status, body) = file.map_or(("404 Not Found", Vec::new()), |body| ("200 OK", body));
                _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                // To look at Jolt while it downloads: half of a package comes, and the rest once this file is gone.
                let hold = std::env::var_os("JOLT_SERVE_HOLD").map(std::path::PathBuf::from).filter(|_| path == "/package");
                let (first, rest) = body.split_at(if hold.is_some() { body.len() / 2 } else { 0 });
                _ = stream.write_all(first);
                while hold.as_ref().is_some_and(|hold| hold.exists()) {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                _ = stream.write_all(rest);
            }
        });
        Self { address, files }
    }

    pub fn serve(&self, path: &str, body: impl Into<Vec<u8>>) {
        self.files.lock().unwrap().insert(path.to_owned(), body.into());
    }

    pub fn source(&self, keys: &[&KeyPair]) -> Source {
        Source { feed: format!("{}/stable.json", self.address), keys: keys.iter().map(|key| key.pk.to_base64()).collect() }
    }

    /// Offers the package as this version.
    pub fn offer(&self, version: &str, package: &[u8], key: &KeyPair) {
        self.offer_with_notes(version, package, "New things", key);
    }

    pub fn offer_with_notes(&self, version: &str, package: &[u8], notes: &str, key: &KeyPair) {
        self.serve("/package", package);
        self.serve("/stable.json", signed(&Feed { notes: notes.into(), ..self.feed(version, package) }, key));
    }

    pub fn feed(&self, version: &str, package: &[u8]) -> Feed {
        let sha256 = Sha256::digest(package).iter().map(|byte| format!("{byte:02x}")).collect();
        let file = File { url: format!("{}/package", self.address), size: package.len() as u64, sha256 };
        Feed {
            channel: Channel::Stable,
            version: version.parse().unwrap(),
            date: "2027-01-05".into(),
            commit: String::new(),
            notes: "New things".into(),
            files: BTreeMap::from([(platform(), file)]),
        }
    }
}

pub fn key() -> KeyPair {
    KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::default()).unwrap()
}

pub fn sign(text: &str, key: &KeyPair) -> String {
    minisign::sign(Some(&key.pk), &key.sk, text.as_bytes(), None, None).unwrap().into_string()
}

pub fn signed(feed: &Feed, key: &KeyPair) -> Vec<u8> {
    let feed = serde_json::to_string(feed).unwrap();
    let signature = sign(&feed, key);
    serde_json::to_vec(&Signed { feed, signature }).unwrap()
}
