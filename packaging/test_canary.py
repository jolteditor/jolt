"""Exercise publication against a local Git remote and a stand-in for GitHub Releases."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import canary

REPO = "jolteditor/jolt"
VERSION = "0.2.0-canary.313"
TAG = "canary-0.2.0-313"


def metadata(folder, version, commit, tag, packages):
    files = {}
    lines = []
    for platform in canary.PLATFORMS:
        name = next(name for name in packages if platform in name and name.endswith((".tar.gz", ".exe")))
        url = f"https://github.com/{REPO}/releases/download/{tag}/{name}"
        files[platform] = {"url": url, "sha256": packages[name]}
        lines.append(f"{platform} {packages[name]} {url}\n")
    feed = dict(channel="canary", version=version, files=files, commit=commit, date="2027-01-01")
    (folder / "canary.json").write_text(json.dumps(dict(feed=json.dumps(feed), signature="test")))
    (folder / "canary.txt").write_text("".join(lines))
    (folder / "SHA256SUMS").write_text("".join(f"{packages[name]}  {name}\n" for name in sorted(packages)))


class Publication(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(tmp.name)
        self.enterContext(patch.dict(os.environ, GH_REPO=REPO, GIT_CONFIG_GLOBAL=os.devnull,
                                     GIT_AUTHOR_NAME="Test", GIT_AUTHOR_EMAIL="test@example.org",
                                     GIT_COMMITTER_NAME="Test", GIT_COMMITTER_EMAIL="test@example.org"))
        self.enterContext(patch("canary.time.sleep"))
        self.enterContext(patch("canary.gh", side_effect=self.github))
        self.verify = self.enterContext(patch("canary.verify_signature"))
        git = canary.git
        git("init", "-q", "-b", "master")
        git("init", "-q", "--bare", "remote.git")
        git("remote", "add", "origin", "remote.git")
        Path("Cargo.toml").write_text('version = "0.2.0"\n')
        git("add", "Cargo.toml")
        git("commit", "-qm", "Previous build")
        self.last = git("rev-parse", "HEAD")
        folder = Path("feed")
        folder.mkdir()
        old = "0.2.0-canary.312"
        metadata(folder, old, self.last, "canary", {f: "a"*64 for f in canary.package_names(old)})
        self.base = canary.commit_metadata(folder, old)
        git("push", "-q", "origin", f"{self.base}:refs/heads/canary-feed")
        Path("code.rs").touch()
        git("add", "code.rs")
        git("commit", "-qm", "Change code")
        self.commit = git("rev-parse", "HEAD")
        packages = Path("packages")
        packages.mkdir()
        for name in canary.package_names(VERSION):
            (packages / name).write_text(name)
        metadata(folder, VERSION, self.commit, TAG, {p.name: canary.digest(p) for p in packages.iterdir()})
        self.draft = None
        self.remote = {}
        self.failure = None
        self.uploads = []

    def github(self, *args):
        command = args[1]
        if command == "--paginate":
            return "" if self.draft is None else json.dumps(dict(tag_name=TAG, draft=self.draft, prerelease=True))
        if args[0] == "api" and args[1].endswith("/tags/" + TAG):
            return self.commit
        self.assertEqual(args[2], TAG)
        if command == "create":
            self.assertIsNone(self.draft)
            self.assertIn("--draft", args)
            self.assertIn("--prerelease", args)
            self.assertIn("--latest=false", args)
            self.assertEqual(args[args.index("--target") + 1], self.commit)
            self.draft = True
        elif command == "view":
            assets = [dict(name=k, state="uploaded", digest="sha256:" + hashlib.sha256(v).hexdigest())
                      for k, v in self.remote.items()]
            return json.dumps(dict(tagName=TAG, isDraft=self.draft, isPrerelease=True,
                                   targetCommitish=self.commit, assets=assets))
        elif command == "upload":
            self.assertTrue(self.draft)
            for path in args[3:]:
                if isinstance(path, Path):
                    if path.name == self.failure:
                        raise subprocess.CalledProcessError(1, "upload")
                    self.uploads.append(path.name)
                    self.remote[path.name] = path.read_bytes()
        elif command == "edit":
            self.assertIn("--draft=false", args)
            self.assertIn("--latest=false", args)
            self.draft = False
        elif command == "download":
            self.assertFalse(self.draft)
            if self.failure == "download":
                raise subprocess.CalledProcessError(1, "download")
            for name in canary.METADATA:
                (args[args.index("--dir") + 1] / name).write_bytes(self.remote[name])
        else:
            self.fail(f"Unknown command {args}")

    def publish(self):
        canary.publish(REPO, VERSION, self.base)

    def test_plan_uses_branch_and_refuses_downgrades(self):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            canary.plan("313")
        self.assertEqual(dict(line.split("=") for line in output.getvalue().splitlines()),
                         dict(version=VERSION, tag=TAG, base=self.base, last=self.last))
        with self.assertRaises(ValueError):
            canary.plan("311")

    def test_missing_branch_is_not_a_first_release(self):
        canary.git("update-ref", "-d", "refs/remotes/origin/canary-feed")
        with self.assertRaises(subprocess.CalledProcessError):
            canary.plan("313")

    def test_invalid_published_signature_keeps_previous_feed(self):
        self.verify.side_effect = [None, subprocess.CalledProcessError(1, "verify-canary")]
        with self.assertRaises(subprocess.CalledProcessError):
            self.publish()
        self.assertFalse(self.draft)
        self.assertEqual(canary.current()[0], self.base)

    def test_only_docs_changed(self):
        canary.git("switch", "-q", "--detach", self.last)
        Path("README.md").touch()
        canary.git("add", "README.md")
        canary.git("commit", "-qm", "Change docs")
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            canary.plan("313")
        self.assertEqual(output.getvalue(), "")

    def test_interrupted_draft_resumes_without_replacing_uploaded_packages(self):
        self.failure = "canary.txt"
        with self.assertRaises(subprocess.CalledProcessError):
            self.publish()
        self.assertEqual(canary.current()[0], self.base)
        self.assertTrue(self.draft)
        self.failure = None
        self.publish()
        self.assertEqual(len(self.uploads), 13)
        self.assertFalse(self.draft)
        head, feed = canary.current()
        self.assertEqual(feed["version"], VERSION)
        self.assertEqual(canary.git("rev-parse", head + "^"), self.base)
        self.assertEqual(set(canary.git("ls-tree", "--name-only", head).splitlines()), set(canary.METADATA))
        self.publish()
        self.assertEqual(canary.current()[0], head)

    def test_published_release_is_reusable_after_failed_download(self):
        self.failure = "download"
        with self.assertRaises(subprocess.CalledProcessError):
            self.publish()
        self.assertFalse(self.draft)
        self.assertEqual(canary.current()[0], self.base)
        self.failure = None
        self.publish()
        self.assertEqual(len(self.uploads), 13)
        self.assertEqual(canary.current()[1]["version"], VERSION)

    def test_wrong_checksum_cannot_advance_feed(self):
        Path("feed/SHA256SUMS").write_text("wrong")
        with self.assertRaises(ValueError):
            self.publish()
        self.assertEqual(canary.current()[0], self.base)
        self.assertIsNone(self.draft)

    def test_concurrent_push_is_never_overwritten(self):
        other = canary.commit_metadata(Path("feed"), "other", self.base)
        canary.git("push", "-q", str(Path("remote.git").resolve()), f"{other}:refs/heads/canary-feed")
        self.assertEqual(canary.current()[0], self.base)
        with self.assertRaises(subprocess.CalledProcessError):
            self.publish()
        self.assertEqual(canary.git("--git-dir=remote.git", "rev-parse", "canary-feed"), other)

    def test_cleanup_only_deletes_old_published_canaries(self):
        tags = ["canary", "v0.1.0", "different", "canary-0.2.0-314", *[f"canary-0.2.0-{n}" for n in range(306, 314)]]
        rows = [dict(tag_name=t, prerelease=not t.endswith("-306"), draft=t.endswith("-307")) for t in tags]
        with self.assertRaises(ValueError):
            canary.prune(VERSION)
        self.publish()
        with patch("canary.releases", return_value=rows), patch("canary.gh") as gh:
            canary.prune(VERSION)
            gh.assert_called_once_with("release", "delete", "canary-0.2.0-308", "--cleanup-tag", "--yes")
