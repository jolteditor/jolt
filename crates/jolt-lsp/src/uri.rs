// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lsp/src/api/LspClientDescriptor.kt in intellij-community
// (getFileUri, findFileByUri).

//! Between file paths and `file:` URIs.

use anyhow::{Context as _, Result};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf, WorkerPath};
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

pub fn path_to_uri(path: &MachinePath) -> Result<Uri> {
    let on_machine = path.on_machine();
    let is_windows = on_machine.is_of_windows();
    let mut bytes = on_machine.into_bytes();
    if is_windows {
        std::str::from_utf8(&bytes).context("the path is not Unicode")?;
        bytes.iter_mut().filter(|byte| **byte == b'\\').for_each(|byte| *byte = b'/');
    }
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
/// The path that a server on `machine` means.
pub fn uri_to_path(uri: &Uri, machine: &Machine) -> Option<MachinePathBuf> {
    let rest = uri.as_str().strip_prefix(SCHEME)?;
    let (host, path) = match rest.strip_prefix("//") {
        Some(rest) => rest.split_at(rest.find('/')?),
        None => ("", rest),
    };
    let path: Vec<u8> = percent_decode_str(path).collect();
    // RFC 8089 reads the host `localhost` as this computer.
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        Some(bytes_path(path, machine))
    } else {
        Some(bytes_path([b"//", host.as_bytes(), &path].concat(), machine))
    }
}

fn bytes_path(mut path: Vec<u8>, machine: &Machine) -> MachinePathBuf {
    let has_drive = matches!(path[..], [b'/', drive, b':', ..] if drive.is_ascii_alphabetic());
    let is_windows = if *machine == Machine::Local { cfg!(windows) } else { has_drive || path.starts_with(b"//") };
    if is_windows && has_drive {
        path.remove(0);
        // Windows ignores the drive's case, but `Path` doesn't.
        path[..1].make_ascii_uppercase();
    }
    MachinePathBuf::on(machine, &if is_windows { WorkerPath::of_windows(path) } else { WorkerPath::of_unix(path) })
}

pub(crate) fn uri_of(path: &MachinePath) -> Option<Uri> {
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
            assert_eq!(uri_to_path(&path_to_uri(MachinePath::new(path)).unwrap(), &Machine::Local), Some(path.into()));
        }
        assert_eq!(uri_to_path(&"file://localhost/a".parse().unwrap(), &Machine::Local), Some("/a".into()));
        assert_eq!(uri_to_path(&"untitled:a".parse().unwrap(), &Machine::Local), None);
    }

    #[test]
    fn what_a_server_elsewhere_means_is_there() {
        let machine = Machine::Server("box".into());
        let path = |uri: &str| uri_to_path(&uri.parse().unwrap(), &machine).unwrap();
        assert_eq!(path("file:///home/me/a%20b.rs"), MachinePath::new("ssh://box/home/me/a b.rs"));
        assert_eq!(path("file:///c%3A/a.rs"), MachinePath::new(r"ssh://box/C:\a.rs"));
        for text in ["file:///home/me/a%20b.rs", "file:///c%3A/a.rs"] {
            assert_eq!(path_to_uri(&path(text)).unwrap().as_str(), text);
        }
    }
}
