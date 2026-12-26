//! Gets the feed and the packages.

use std::fs;
use std::io::{Read, Write as _};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use semver::Version;
use sha2::{Digest as _, Sha256};
use tempfile::NamedTempFile;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

use crate::feed::{File, Source, Update};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// For the whole of a feed, and for each piece of a package, which may take long as a whole.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// More than any feed has, so that a wrong answer can't fill the memory.
const LARGEST_FEED: u64 = 1024 * 1024;

fn agent(local: bool, version: &Version) -> Agent {
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .build();
    Agent::config_builder()
        .https_only(!local)
        .tls_config(tls)
        // A program without a name may be taken for a bot. It tells no more than the download does.
        .user_agent(format!("Jolt/{version} ({})", crate::feed::platform()))
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(READ_TIMEOUT))
        .timeout_per_read(Some(READ_TIMEOUT))
        .build()
        .new_agent()
}

pub fn feed(source: &Source, version: &Version) -> Result<Vec<u8>> {
    let mut answer = agent(source.is_local(), version).get(&source.feed).call().context("Cannot look for updates")?;
    answer.body_mut().with_config().limit(LARGEST_FEED).read_to_vec().context("Cannot read the update feed")
}

/// Why a connection failed, without what was being done.
pub fn reason(error: &anyhow::Error) -> String {
    match error.chain().find_map(|cause| cause.downcast_ref()) {
        Some(ureq::Error::Io(cause)) => cause.to_string(),
        _ => error.root_cause().to_string(),
    }
}

/// Puts the package at `target`, where it may be already.
pub fn package(
    source: &Source,
    update: &Update,
    target: &Path,
    version: &Version,
    mut progress: impl FnMut(u64),
    cancelled: &AtomicBool,
) -> Result<()> {
    if target.exists() && check(target, &update.file).is_ok() {
        progress(update.file.size);
        return Ok(());
    }
    // Only the newest one is of use.
    let folder = target.parent().context("no folder")?;
    if folder.exists() {
        fs::remove_dir_all(folder).context("Cannot remove the update downloaded before")?;
    }
    fs::create_dir_all(folder)?;
    let answer = agent(source.is_local(), version).get(&update.file.url).call().context("Cannot download the update")?;
    // One byte more than there should be tells that it is too long.
    let mut body = answer.into_body().into_with_config().limit(update.file.size + 1).reader();
    let mut file = NamedTempFile::new_in(folder)?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        if cancelled.load(Ordering::Relaxed) {
            bail!("The download was cancelled");
        }
        let read = body.read(&mut buffer).context("Cannot download the update")?;
        if read == 0 {
            break;
        }
        size += read as u64;
        if size > update.file.size {
            bail!("The update is longer than it should be");
        }
        hash.update(&buffer[..read]);
        file.write_all(&buffer[..read]).context("Cannot save the update")?;
        progress(size);
    }
    compare(size, hash, &update.file)?;
    file.as_file().sync_all()?;
    file.persist(target).context("Cannot save the update")?;
    Ok(())
}

/// Whether the file at `path` is the one the feed tells of.
pub fn check(path: &Path, expected: &File) -> Result<()> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return compare(size, hash, expected);
        }
        size += read as u64;
        hash.update(&buffer[..read]);
    }
}

fn compare(size: u64, hash: Sha256, expected: &File) -> Result<()> {
    if size != expected.size {
        bail!("The update has {size} bytes, not {}", expected.size);
    }
    if hexadecimal(&hash.finalize()) != expected.sha256 {
        bail!("The update is not the file that was released");
    }
    Ok(())
}

pub fn hexadecimal(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_leaves_out_what_was_being_done() {
        // Nothing listens on the port of a listener that is gone.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let source = Source { feed: format!("http://127.0.0.1:{port}/feed"), keys: Vec::new() };
        let error = feed(&source, &Version::new(1, 0, 0)).unwrap_err();
        assert!(format!("{error:#}").starts_with("Cannot look for updates: "));
        let reason = reason(&error);
        assert!(reason.contains("refused") && !reason.contains("Cannot look"), "{reason}");
        assert_eq!(super::reason(&anyhow::anyhow!("inner").context("outer")), "inner");
    }
}
