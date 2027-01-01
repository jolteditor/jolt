//! What the newest version is: a signed file for each channel.

use std::collections::BTreeMap;
use std::fmt;

use anyhow::{Context as _, Result, bail};
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::{Deserialize, Serialize};

const FEEDS: &str = "https://updates.jolteditor.com";
/// The public keys of the feeds, each channel's own and then the spare, whose private half is kept offline.
/// `docs/distribution.md` tells how. Never remove one that a released version was signed with.
const STABLE_KEYS: &[&str] = &["U0xDEkqqz0nFIS5/FwbCGgPTvMCYBGdv/pcPNdSkEj22E14ztfxq/Ss2", SPARE_KEY];
const CANARY_KEYS: &[&str] = &["U0x34IIi6tgq7P2zQX4dv3EZFNReMNZhvgHwIvqDMjQcZDoSHVOFKb73", SPARE_KEY];
const SPARE_KEY: &str = "U0yErg4bZ7nIOT3TGLNTyGm3UTBP6yaa6RKsImjqGBYZaIQX5kaF8HQG";

/// A line of versions. Canary is made from every commit that passes the tests. It and stable are two apps, installed side
/// by side, so none changes to the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Stable,
    Canary,
}

impl Channel {
    /// The version tells: canary ones are called `0.3.0-canary.142`.
    pub fn of(version: &Version) -> Self {
        if version.pre.split('.').next() == Some("canary") { Self::Canary } else { Self::Stable }
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Stable => "stable",
            Self::Canary => "canary",
        })
    }
}

/// Where to look for new versions, and whose signature to trust.
#[derive(Clone, Debug)]
pub struct Source {
    pub feed: String,
    /// minisign's public keys, any of which may have signed.
    pub keys: Vec<String>,
}

/// The file as it is served. The feed is in it as text, so that the signature is for the very bytes that are read, and the
/// two can't come from different versions of the site.
#[derive(Deserialize, Serialize)]
pub struct Signed {
    pub feed: String,
    /// minisign's signature file.
    pub signature: String,
}

/// The channel and version are in what is signed. Otherwise an old release, with its genuine signature, could be passed off
/// as an update.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Feed {
    pub channel: Channel,
    pub version: Version,
    /// The release's day, `2027-01-05`.
    pub date: String,
    /// What it was made from. Canary's next version is made if there is something new since.
    #[serde(default)]
    pub commit: String,
    /// What is new, in Markdown.
    #[serde(default)]
    pub notes: String,
    /// The packages by [`platform`].
    pub files: BTreeMap<String, File>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct File {
    pub url: String,
    pub size: u64,
    /// In lower case hexadecimal digits.
    pub sha256: String,
}

/// A version newer than the one that runs.
#[derive(Clone, Debug)]
pub struct Update {
    pub version: Version,
    pub date: String,
    pub notes: String,
    pub(crate) file: File,
}

impl Update {
    /// The size of the download in bytes.
    pub fn size(&self) -> u64 {
        self.file.size
    }
}

/// The name of this system in a feed, such as `macos-aarch64` or `windows-x86_64`.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

impl Source {
    /// Where a released Jolt of this channel looks.
    pub fn built_in(channel: Channel) -> Self {
        let keys = match channel {
            Channel::Stable => STABLE_KEYS,
            Channel::Canary => CANARY_KEYS,
        };
        Self { feed: format!("{FEEDS}/{channel}.json"), keys: keys.iter().map(|key| key.to_string()).collect() }
    }

    /// Only a feed on this computer, in tests, may do without TLS.
    pub(crate) fn is_local(&self) -> bool {
        self.feed.starts_with("http://127.0.0.1:")
    }

    /// The update that the answer of the feed's server has for `version`, if any.
    pub(crate) fn read(&self, answer: &[u8], version: &Version) -> Result<Option<Update>> {
        let signed: Signed = serde_json::from_slice(answer).context("Not an update feed")?;
        self.verify(&signed)?;
        let feed: Feed = serde_json::from_str(&signed.feed).context("Cannot read the update feed")?;
        let channel = Channel::of(version);
        if feed.channel != channel || Channel::of(&feed.version) != channel {
            bail!("The update feed is for {} {}, not for {channel} versions", feed.channel, feed.version);
        }
        if feed.version.cmp_precedence(version).is_le() {
            return Ok(None);
        }
        let Some(file) = feed.files.get(&platform()) else {
            log::info!("Jolt {} is out, but not for {}", feed.version, platform());
            return Ok(None);
        };
        if !file.url.starts_with("https://") && !self.is_local() {
            bail!("The update is not at a secure address: {}", file.url);
        }
        Ok(Some(Update { version: feed.version, date: feed.date, notes: feed.notes, file: file.clone() }))
    }

    /// Check the signature against this source's keys, including before publishing a downloaded feed.
    pub fn verify(&self, signed: &Signed) -> Result<()> {
        let signature = Signature::decode(&signed.signature).context("Cannot read the update feed's signature")?;
        for key in &self.keys {
            let key = PublicKey::from_base64(key).context("Cannot read an update key")?;
            if key.verify(signed.feed.as_bytes(), &signature, false).is_ok() {
                return Ok(());
            }
        }
        bail!("The update feed is not signed by Jolt's developers")
    }
}
