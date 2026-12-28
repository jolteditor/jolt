// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/log/GitCommitSignatureLoaderSharedCache.kt
// - plugins/git4idea/backend/src/log/GitCommitSignatureStatusProvider.kt
// - plugins/git4idea/backend/src/log/SuspendingGitCommitSignatureLoader.kt

//! The signatures of commits as the log and the histories of files show them, in a column and in the commits' details: loaded
//! for the commits in view, and kept for a while for all of them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, BorrowAppContext as _, Context, Global, Task};
use jolt_git::{Progress, Repository, Signature, Unverified};
use jolt_ui::ActiveTheme as _;
use jolt_ui::notification_balloon::escape_html;

use crate::main_menu::git_message;

/// How long after its last use a signature is forgotten, and how many are kept.
const KEPT: Duration = Duration::from_secs(60);
const MOST_KEPT: usize = 1000;

pub(crate) type Signatures = HashMap<String, Signature>;

/// `GitIcons.Verified` and `GitIcons.Signed`.
pub(crate) fn icon(signature: &Signature) -> &'static str {
    match signature {
        Signature::Verified { .. } => "verified.svg",
        Signature::NotVerified(_) | Signature::Bad => "signed.svg",
    }
}

pub(crate) fn text(signature: &Signature, cx: &App) -> String {
    let key = match signature {
        Signature::Verified { .. } => "commit.signature.verified",
        Signature::NotVerified(_) => "commit.signature.unverified",
        Signature::Bad => "commit.signature.bad",
    };
    git_message(key, cx)
}

/// What its icon in a commit's details tells, as HTML.
pub(crate) fn description(signature: &Signature, cx: &App) -> String {
    match signature {
        Signature::Verified { signer, fingerprint } => {
            let gray = jolt_ui::html::color_text(cx.theme().color_or("Label.infoForeground", 0x808080));
            let (by_text, print_text) = (git_message("commit.signature.signed.by", cx), git_message("commit.signature.fingerprint", cx));
            let (signer, fingerprint) = (escape_html(signer), escape_html(fingerprint));
            let details = format!("{print_text}<br/>{fingerprint}<br/><br/>{by_text}<br/>{signer}");
            format!("{}<br/><br/><span style=\"color: {gray}\">{details}</span>", text(signature, cx))
        }
        Signature::NotVerified(reason) => {
            let reason = match reason {
                Unverified::Unknown => "unknown",
                Unverified::Expired => "expired",
                Unverified::ExpiredKey => "expired.key",
                Unverified::RevokedKey => "revoked.key",
                Unverified::CannotVerify => "cannot.verify",
            };
            let reason = git_message(&format!("commit.signature.unverified.reason.{reason}"), cx);
            escape_html(&crate::main_menu::message("messages.GitBundle", "commit.signature.unverified.with.reason", &[&reason], cx))
        }
        Signature::Bad => escape_html(&text(signature, cx)),
    }
}

/// The signatures of all repositories read lately, with when each was last asked for.
#[derive(Default)]
struct Cache(HashMap<(PathBuf, String), (Signature, Instant)>);

impl Global for Cache {}

impl Cache {
    fn get(&mut self, repository: &Repository, hashes: &[String], now: Instant) -> Signatures {
        self.0.retain(|_, (_, used)| now.duration_since(*used) < KEPT);
        let mut found = Signatures::new();
        for hash in hashes {
            if let Some((signature, used)) = self.0.get_mut(&(repository.root().to_owned(), hash.clone())) {
                *used = now;
                found.insert(hash.clone(), signature.clone());
            }
        }
        found
    }

    fn add(&mut self, repository: &Repository, signatures: &Signatures, now: Instant) {
        let entry = |(hash, signature): (&String, &Signature)| ((repository.root().to_owned(), hash.clone()), (signature.clone(), now));
        self.0.extend(signatures.iter().map(entry));
        while self.0.len() > MOST_KEPT {
            let Some(oldest) = self.0.iter().min_by_key(|(_, (_, used))| *used).map(|(key, _)| key.clone()) else { return };
            self.0.remove(&oldest);
        }
    }
}

/// Loads signatures for a view, the last request alone.
#[derive(Default)]
pub(crate) struct SignatureLoader {
    running: Option<(Progress, Task<()>)>,
}

impl SignatureLoader {
    /// Gives the owner the signatures that these commits have: those known at once, and the others when git has checked them.
    pub(crate) fn load<V: 'static>(
        &mut self,
        repository: &Repository,
        hashes: Vec<String>,
        loaded: impl Fn(&mut V, Signatures, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Signatures {
        self.stop();
        let now = cx.background_executor().now();
        let known = cx.update_default_global(|cache: &mut Cache, _| cache.get(repository, &hashes, now));
        let missing: Vec<String> = hashes.into_iter().filter(|hash| !known.contains_key(hash)).collect();
        if missing.is_empty() {
            return known;
        }
        let progress = Progress::default();
        let (repository, stopped) = (repository.clone(), progress.clone());
        let task = cx.spawn(async move |this, cx| {
            let root = repository.clone();
            let signatures = cx.background_spawn(async move { repository.signatures(&missing, &stopped) }).await;
            let signatures = match signatures {
                Ok(Some(signatures)) => signatures,
                Ok(None) => return,
                Err(error) => return log::info!("Failed to load commit signatures: {}", error.0),
            };
            this.update(cx, |this, cx| {
                let now = cx.background_executor().now();
                cx.update_default_global(|cache: &mut Cache, _| cache.add(&root, &signatures, now));
                loaded(this, signatures, cx);
            })
            .ok();
        });
        self.running = Some((progress, task));
        known
    }

    /// Drops the request that runs. Git isn't stopped on Windows, where that can leave the program that checks hanging.
    pub(crate) fn stop(&mut self) {
        if let Some((progress, _)) = self.running.take()
            && !cfg!(windows)
        {
            progress.cancel();
        }
    }
}

impl Drop for SignatureLoader {
    fn drop(&mut self) {
        self.stop();
    }
}
