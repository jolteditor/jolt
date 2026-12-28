// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/branch/GitDeleteTagOperation.java
// - plugins/git4idea/backend/src/branch/GitDeleteRemoteTagOperation.java

//! Deleting tags, here and on the remotes.

use crate::{Error, Repository, Result};

/// What deleting a tag on the remotes came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteTagDeletion {
    /// How many remotes had the tag and don't have it any more.
    pub deleted: usize,
    /// What the remotes that couldn't be asked, or didn't delete it, said.
    pub errors: Vec<Error>,
}

impl Repository {
    /// What a tag points to: the tag object of an annotated one, else its commit.
    pub fn tag_target(&self, name: &str) -> Option<String> {
        let output = self.run(self.git().args(["rev-parse", "--verify", "-q", &full_name(name)])).ok()?;
        Some(String::from_utf8_lossy(&output.stdout).trim().to_owned()).filter(|hash| !hash.is_empty())
    }

    /// Makes a tag on a commit. A signed one needs a message, so with `tag.gpgSign` its name is the message.
    pub fn create_tag_on(&self, name: &str, commit: &str) -> Result<()> {
        let signs = self.run(self.git().args(["config", "--type=bool", "tag.gpgSign"]));
        let is_signed = signs.is_ok_and(|output| output.stdout.starts_with(b"true"));
        self.create_tag(name, false, if is_signed { name } else { "" }, commit)
    }

    pub fn delete_tag(&self, name: &str) -> Result<()> {
        self.run(self.git().args(["tag", "-d", name])).map(|_| ())
    }

    /// Makes a deleted tag again as it was, unless there is another of its name by now.
    pub fn restore_tag(&self, name: &str, target: &str) -> Result<()> {
        self.run(self.git().args(["update-ref", &full_name(name), target, ""])).map(|_| ())
    }

    /// Deletes a tag on every remote that has it, unless it points to something other than `target` there.
    pub fn delete_remote_tag(&self, name: &str, target: &str) -> Result<RemoteTagDeletion> {
        let full = full_name(name);
        let mut result = RemoteTagDeletion::default();
        for remote in self.remotes()? {
            let listed = match self.run(self.git().args(["ls-remote", "--tags", &remote, &full])) {
                Ok(output) => String::from_utf8_lossy(&output.stdout).into_owned(),
                Err(error) => {
                    result.errors.push(error);
                    continue;
                }
            };
            if !listed.lines().any(|line| line.split_once('\t').is_some_and(|(_, reference)| reference == full)) {
                continue;
            }
            let lease = format!("--force-with-lease={full}:{target}");
            match self.run(self.git().args(["push", &lease, &remote, &format!(":{full}")])) {
                Ok(_) => result.deleted += 1,
                Err(error) => result.errors.push(error),
            }
        }
        Ok(result)
    }
}

fn full_name(name: &str) -> String {
    format!("refs/tags/{name}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout::tests::{git, repository};

    #[test]
    fn deletes_a_tag_and_makes_it_again() {
        let (dir, repository) = repository();
        git(dir.path(), &["tag", "-a", "-m", "The first one", "v1", "main"]);
        let target = repository.tag_target("v1").unwrap();
        assert_ne!(target, repository.head().unwrap(), "an annotated tag is an object of its own");
        repository.create_tag_on("light", "main").unwrap();
        assert_eq!(repository.tag_target("light"), repository.head());
        repository.delete_tag("v1").unwrap();
        assert_eq!(repository.tag_target("v1"), None);
        repository.restore_tag("v1", &target).unwrap();
        assert_eq!(git(dir.path(), &["tag", "-n", "-l", "v1"]), "v1              The first one");
        assert!(repository.restore_tag("v1", &repository.head().unwrap()).is_err(), "there is one already");
        assert!(repository.delete_tag("v2").is_err());
    }

    #[test]
    fn deletes_a_tag_on_the_remotes_that_have_it() {
        let (dir, repository) = repository();
        let remotes = tempfile::tempdir().unwrap();
        for name in ["one", "two"] {
            let path = remotes.path().join(name);
            git(dir.path(), &["init", "-q", "--bare", path.to_str().unwrap()]);
            git(dir.path(), &["remote", "add", name, path.to_str().unwrap()]);
        }
        git(dir.path(), &["tag", "v1", "main"]);
        git(dir.path(), &["tag", "v10", "main"]);
        git(dir.path(), &["push", "-q", "one", "v1", "v10"]);
        let target = repository.tag_target("v1").unwrap();
        let other = git(dir.path(), &["rev-parse", "other"]);
        let refused = repository.delete_remote_tag("v1", &other).unwrap();
        assert_eq!((refused.deleted, refused.errors.len()), (0, 1), "it has moved on the remote");
        assert_eq!(repository.delete_remote_tag("v1", &target).unwrap(), RemoteTagDeletion { deleted: 1, errors: Vec::new() });
        assert!(git(dir.path(), &["ls-remote", "--tags", "one"]).ends_with("refs/tags/v10"));
        assert_eq!(repository.delete_remote_tag("v1", &target).unwrap(), RemoteTagDeletion::default());
    }
}
