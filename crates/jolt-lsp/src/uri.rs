// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lsp/src/api/LspClientDescriptor.kt in intellij-community
// (getFileUri, findFileByUri).

//! Between file paths and `file:` URIs.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use lsp_types::Uri;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, percent_encode};

const SCHEME: &str = "file:";
/// What a URI's path may contain as it is (RFC 3986's `pchar`), and its separator.
const ENCODED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'!')
    .remove(b'$')
    .remove(b'&')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'*')
    .remove(b'+')
    .remove(b',')
    .remove(b';')
    .remove(b'=')
    .remove(b':')
    .remove(b'@')
    .remove(b'/');

pub fn path_to_uri(path: &Path) -> Result<Uri> {
    let bytes = path_bytes(path)?;
    uri_text(&bytes).parse().with_context(|| format!("no URI for {}", path.display()))
}

fn uri_text(path: &[u8]) -> String {
    let encode = |bytes| percent_encode(bytes, ENCODED).to_string();
    match path {
        // `//host/share`: the host becomes the URI's authority.
        [b'/', b'/', ..] => format!("{SCHEME}{}", encode(path)),
        // `C:/folder`, written as VS Code does (`lowercaseWindowsDriveAndEscapeColon`).
        [drive, b':', rest @ ..] if drive.is_ascii_alphabetic() => {
            format!("{SCHEME}///{}%3A{}", drive.to_ascii_lowercase() as char, encode(rest))
        }
        _ => format!("{SCHEME}//{}", encode(path)),
    }
}

/// The path of a `file:` URI; none for another scheme.
pub fn uri_to_path(uri: &Uri) -> Option<PathBuf> {
    let rest = uri.as_str().strip_prefix(SCHEME)?;
    let (host, path) = match rest.strip_prefix("//") {
        Some(rest) => rest.split_at(rest.find('/')?),
        None => ("", rest),
    };
    let path: Vec<u8> = percent_decode_str(path).collect();
    // RFC 8089 reads the host `localhost` as this computer.
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        bytes_path(path)
    } else {
        bytes_path([b"//", host.as_bytes(), &path].concat())
    }
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> Result<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt as _;
    Ok(path.as_os_str().as_bytes().to_vec())
}

#[cfg(unix)]
fn bytes_path(bytes: Vec<u8>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    Some(std::ffi::OsString::from_vec(bytes).into())
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> Result<Vec<u8>> {
    Ok(path.to_str().context("the path is not Unicode")?.replace('\\', "/").into_bytes())
}

#[cfg(not(unix))]
fn bytes_path(bytes: Vec<u8>) -> Option<PathBuf> {
    let path = String::from_utf8(bytes).ok()?;
    let mut path = match path.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => path[1..].to_string(),
        _ => path,
    };
    // Windows ignores the drive's case, but `Path` doesn't.
    if path.as_bytes().get(1) == Some(&b':') {
        path[..1].make_ascii_uppercase();
    }
    Some(path.replace('/', "\\").into())
}

pub(crate) fn uri_of(path: &Path) -> Option<Uri> {
    path_to_uri(path).inspect_err(|error| log::warn!("{error:#}")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_texts() {
        assert_eq!(uri_text(b"/a b/c#d%.rs"), "file:///a%20b/c%23d%25.rs");
        assert_eq!(uri_text("/é/[x]".as_bytes()), "file:///%C3%A9/%5Bx%5D");
        assert_eq!(uri_text(b"C:/a b"), "file:///c%3A/a%20b");
        assert_eq!(uri_text(b"//wsl.localhost/Ubuntu"), "file://wsl.localhost/Ubuntu");
    }

    #[cfg(unix)]
    #[test]
    fn paths_round_trip() {
        for path in ["/a b/c#d%.rs", "/é/[x]/𝄞?.py", "/a+b&c=d@e"] {
            assert_eq!(uri_to_path(&path_to_uri(Path::new(path)).unwrap()), Some(path.into()));
        }
        assert_eq!(uri_to_path(&"file://localhost/a".parse().unwrap()), Some("/a".into()));
        assert_eq!(uri_to_path(&"untitled:a".parse().unwrap()), None);
    }
}
