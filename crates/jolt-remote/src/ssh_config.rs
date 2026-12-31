//! The hosts that the user's SSH configuration names, for the user to choose from. What a connection uses of the configuration is up
//! to `ssh`.

use std::fs;
use std::path::{Path, PathBuf};

/// A name for a host in `~/.ssh/config`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamedHost {
    pub name: String,
    /// `HostName` and `User` of its own section.
    pub host: Option<String>,
    pub user: Option<String>,
}

/// Files that include others, one in the other, at most: `READCONF_MAX_DEPTH` of OpenSSH.
const DEPTH: usize = 16;

/// Those without wildcards, in their order.
pub fn named_hosts() -> Vec<NamedHost> {
    let mut hosts = Vec::new();
    if let Some(folder) = std::env::home_dir().map(|home| home.join(".ssh")) {
        read(&folder.join("config"), &folder, 0, &mut hosts);
    }
    hosts
}

fn read(file: &Path, folder: &Path, depth: usize, hosts: &mut Vec<NamedHost>) {
    let Ok(text) = fs::read(file) else { return };
    // Those of the section that a line is in.
    let mut section = 0..0;
    for line in String::from_utf8_lossy(&text).lines() {
        let Some((keyword, values)) = words(line) else { continue };
        match keyword.to_ascii_lowercase().as_str() {
            "host" => {
                let start = hosts.len();
                for name in values {
                    if !name.contains(['*', '?', '!']) && hosts.iter().all(|host| host.name != name) {
                        hosts.push(NamedHost { name, ..NamedHost::default() });
                    }
                }
                section = start..hosts.len();
            }
            "match" => section = 0..0,
            "hostname" => hosts[section.clone()].iter_mut().for_each(|host| keep(&mut host.host, &values)),
            "user" => hosts[section.clone()].iter_mut().for_each(|host| keep(&mut host.user, &values)),
            "include" if depth < DEPTH => {
                values.iter().flat_map(|pattern| included(pattern, folder)).for_each(|file| read(&file, folder, depth + 1, hosts));
            }
            _ => {}
        }
    }
}

/// The first value counts.
fn keep(known: &mut Option<String>, values: &[String]) {
    if known.is_none() {
        *known = values.first().cloned();
    }
}

/// A line's keyword and what follows it: words, or texts in quotation marks.
fn words(line: &str) -> Option<(&str, Vec<String>)> {
    let line = line.trim();
    let end = line.find(|c: char| c.is_whitespace() || c == '=').filter(|_| !line.starts_with('#'))?;
    let (keyword, rest) = line.split_at(end);
    let mut rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
    let mut words = Vec::new();
    while !rest.is_empty() && !rest.starts_with('#') {
        let (word, after) = match rest.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        words.push(word.to_owned());
        rest = after.trim_start();
    }
    Some((keyword, words))
}

/// The files that an `Include` names. Wildcards are only known in the name of the file.
fn included(pattern: &str, folder: &Path) -> Vec<PathBuf> {
    let path = match pattern.strip_prefix("~/") {
        Some(rest) => folder.parent().unwrap_or(folder).join(rest),
        None => folder.join(pattern),
    };
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str())) else { return Vec::new() };
    let Some((start, end)) = name.split_once('*') else { return vec![path] };
    let fits = |file: &PathBuf| {
        let name = file.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        name.len() >= start.len() + end.len() && name.starts_with(start) && name.ends_with(end) && !name.starts_with('.')
    };
    let mut files: Vec<_> = fs::read_dir(parent).into_iter().flatten().flatten().map(|entry| entry.path()).filter(fits).collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_with_a_name() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join(".ssh");
        fs::create_dir_all(folder.join("more")).unwrap();
        fs::write(
            folder.join("config"),
            "# Servers\nInclude more/*.conf\nUser everyone\nHost box  \"other box\" *.lan !no\n  HostName=box.example # there\n  user dana\n  User eve\n\
             Match host x\n  User nobody\nHost plain\nHost box\n  HostName later.example\n",
        )
        .unwrap();
        fs::write(folder.join("more/a.conf"), "Host first\n\tHostName 10.0.0.1\n").unwrap();
        fs::write(folder.join("more/b.txt"), "Host none\n").unwrap();
        let mut hosts = Vec::new();
        read(&folder.join("config"), &folder, 0, &mut hosts);
        let host = |name: &str, host: Option<&str>, user: Option<&str>| NamedHost {
            name: name.into(),
            host: host.map(Into::into),
            user: user.map(Into::into),
        };
        let expected = [
            host("first", Some("10.0.0.1"), None),
            host("box", Some("box.example"), Some("dana")),
            host("other box", Some("box.example"), Some("dana")),
            host("plain", None, None),
        ];
        assert_eq!(hosts, expected);
    }
}
