// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/commit/signature/GitCommitSignature.kt
// - plugins/git4idea/backend/src/log/GitCommitSignatureLoader.kt

//! The signatures of commits, as git checks them.

use std::collections::HashMap;

use crate::{Error, Progress, Repository, Result};

/// What git finds of a commit's signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signature {
    Verified { signer: String, fingerprint: String },
    NotVerified(Unverified),
    Bad,
}

/// Why git can't vouch for a signature that fits its commit (`VerificationFailureReason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unverified {
    Unknown,
    Expired,
    ExpiredKey,
    RevokedKey,
    CannotVerify,
}

impl Signature {
    /// By git's letter for it (`%G?`); none for a commit without one.
    fn of_status(status: &str, signer: &str, fingerprint: &str) -> Option<Self> {
        match status {
            "G" => Some(Self::Verified { signer: signer.to_owned(), fingerprint: fingerprint.to_owned() }),
            "U" => Some(Self::NotVerified(Unverified::Unknown)),
            "X" => Some(Self::NotVerified(Unverified::Expired)),
            "Y" => Some(Self::NotVerified(Unverified::ExpiredKey)),
            "R" => Some(Self::NotVerified(Unverified::RevokedKey)),
            "E" => Some(Self::NotVerified(Unverified::CannotVerify)),
            "B" => Some(Self::Bad),
            _ => None,
        }
    }
}

/// The signatures in what git prints: four lines for each commit.
fn parse(output: &str) -> HashMap<String, Signature> {
    let mut lines = output.lines();
    let mut signatures = HashMap::new();
    while let (Some(hash), Some(status), Some(signer), Some(fingerprint)) = (lines.next(), lines.next(), lines.next(), lines.next()) {
        if let Some(signature) = Signature::of_status(status, signer, fingerprint) {
            signatures.insert(hash.to_owned(), signature);
        }
    }
    signatures
}

impl Repository {
    /// The signatures of those of these commits that have one; none once cancelled.
    pub fn signatures(&self, hashes: &[String], progress: &Progress) -> Result<Option<HashMap<String, Signature>>> {
        // Without a commit git would take the current one.
        if hashes.is_empty() {
            return Ok(Some(HashMap::new()));
        }
        let mut command = self.git();
        command.args(["log", "--no-walk=unsorted", "--format=%H%n%G?%n%GS%n%GF"]).args(hashes).arg("--");
        let Some(output) = progress.output(&mut command).map_err(|error| Error(error.to_string()))? else { return Ok(None) };
        if !output.status.success() {
            return Err(Error(String::from_utf8_lossy(&output.stderr).trim().to_owned()));
        }
        Ok(Some(parse(&String::from_utf8_lossy(&output.stdout))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_git_prints() {
        let output = "a1\nG\nAda <ada@example.com>\nSHA256:abc\nb2\nN\n\n\nc3\nU\nBob\nF00\nd4\nB\n\n\ne5\nE\n\n0123\nf6\nR\nEve\nF1\n";
        let signatures = parse(output);
        assert_eq!(signatures.len(), 5, "the unsigned one has none");
        let verified = Signature::Verified { signer: "Ada <ada@example.com>".into(), fingerprint: "SHA256:abc".into() };
        assert_eq!(signatures["a1"], verified);
        assert_eq!(signatures["c3"], Signature::NotVerified(Unverified::Unknown));
        assert_eq!(signatures["d4"], Signature::Bad);
        assert_eq!(signatures["e5"], Signature::NotVerified(Unverified::CannotVerify));
        assert_eq!(signatures["f6"], Signature::NotVerified(Unverified::RevokedKey));
    }
}
