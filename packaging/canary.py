"""Publish a Canary, then advance the three files in canary-feed together. See docs/distribution.md."""

import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

BRANCH = "canary-feed"
METADATA = ("canary.json", "canary.txt", "SHA256SUMS")
VERSION = re.compile(r"(\d+)\.(\d+)\.(\d+)-canary\.(\d+)")
TAG = re.compile(r"canary-\d+\.\d+\.\d+-(\d+)")
PLATFORMS = ("linux-aarch64", "linux-x86_64", "macos-aarch64", "windows-aarch64", "windows-x86_64")


def run(*args, **kwargs):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE, text=True, **kwargs).stdout.strip()


def git(*args, **kwargs):
    return run("git", *args, **kwargs)


def gh(*args):
    return run("gh", *args)


def retry(operation):
    # Each attempt checks what GitHub actually stored, including after a lost response.
    for delay in (2, 4, 8):
        try:
            return operation()
        except subprocess.CalledProcessError as error:
            print(f"{error} Retrying in {delay}s", file=sys.stderr)
            time.sleep(delay)
    return operation()


def version_key(version):
    match = VERSION.fullmatch(version)
    if not match:
        raise ValueError(f"Invalid Canary version: {version}")
    return tuple(map(int, match.groups()))


def tag_for(version):
    version_key(version)
    return "canary-" + version.replace("-canary.", "-")


def read_feed(text):
    signed = json.loads(text)
    feed = json.loads(signed["feed"])
    if not signed["signature"] or feed["channel"] != "canary" or not re.fullmatch(r"[0-9a-f]{40}([0-9a-f]{24})?", feed["commit"]):
        raise ValueError("Invalid Canary feed")
    version_key(feed["version"])
    return feed


def current():
    # Both checkouts fetch all branches. A missing or unreadable feed must fail the job.
    head = git("rev-parse", "--verify", f"refs/remotes/origin/{BRANCH}")
    return head, read_feed(git("show", f"{head}:canary.json"))


def plan(number):
    head, previous = current()
    last = previous["commit"]
    if not git("rev-list", "--max-count=1", f"{last}..HEAD"):
        return
    paths = [".", ":!docs", ":!logo", ":!*.md", ":!.github"]
    if not git("diff", "--name-only", last, "HEAD", "--", *paths):
        return
    base = re.search(r'^version = "([0-9.]+)"$', Path("Cargo.toml").read_text(), re.M)[1]
    version = f"{base}-canary.{number}"
    if version_key(version) <= version_key(previous["version"]):
        raise ValueError("This run would downgrade Canary")
    print(f"version={version}\ntag={tag_for(version)}\nlast={last}\nbase={head}")


def package_names(version):
    for platform in PLATFORMS:
        prefix = f"jolt-{version}-{platform}."
        yield prefix + ("exe" if platform.startswith("windows") else "tar.gz")
        if platform.startswith("linux"):
            yield prefix + "deb"
            yield prefix + "rpm"
        if platform.startswith("macos"):
            yield prefix + "dmg"


def digest(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def verify_signature(file):
    run("target/debug/examples/release", "verify-canary", file)


def validate(folder, repository, tag, checksums):
    verify_signature(folder / "canary.json")
    feed = read_feed((folder / "canary.json").read_text())
    version = feed["version"]
    if tag not in ("canary", tag_for(version)) or set(checksums) != set(package_names(version)):
        raise ValueError(f"Wrong packages for {version}")
    if (folder / "SHA256SUMS").read_text() != "".join(f"{checksums[name]}  {name}\n" for name in sorted(checksums)):
        raise ValueError("SHA256SUMS disagrees with the packages")
    files = feed["files"]
    lines = []
    for platform in PLATFORMS:
        name = f"jolt-{version}-{platform}." + ("exe" if platform.startswith("windows") else "tar.gz")
        url = f"https://github.com/{repository}/releases/download/{tag}/{name}"
        if files[platform]["url"] != url or files[platform]["sha256"] != checksums[name]:
            raise ValueError(f"Wrong URL or digest for {name}")
        lines.append(f"{platform} {checksums[name]} {url}")
    if set(files) != set(PLATFORMS) or (folder / "canary.txt").read_text().splitlines() != lines:
        raise ValueError("Installer manifest disagrees with the feed")
    return feed


def commit_metadata(folder, version, parent=None):
    # A tree of exactly three blobs. Never change the source checkout or its index.
    entries = []
    for name in METADATA:
        blob = git("hash-object", "-w", "--", folder / name)
        entries.append(f"100644 blob {blob}\t{name}\n")
    tree = git("mktree", input="".join(entries))
    return git("commit-tree", tree, *(["-p", parent] if parent else []), "-m", f"Jolt Canary {version}")


def release(tag):
    return json.loads(gh("release", "view", tag, "--json", "tagName,targetCommitish,isDraft,isPrerelease,assets"))


def assets(info):
    return {a["name"]: a["digest"].removeprefix("sha256:") for a in info["assets"]
            if a["state"] == "uploaded" and a.get("digest")}


def download_metadata(tag, folder, remote):
    retry(lambda: gh("release", "download", tag, "--dir", folder, "--clobber",
                     *(arg for name in METADATA for arg in ("--pattern", name))))
    for name in METADATA:
        if digest(folder / name) != remote[name]:
            raise ValueError(f"Incorrect digest for {name}")


def seed(repository):
    # One-time migration. Create only a local orphan branch, and refuse to replace it.
    remote = assets(retry(lambda: release("canary")))
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        download_metadata("canary", folder, remote)
        version = read_feed((folder / "canary.json").read_text())["version"]
        validate(folder, repository, "canary", {name: remote[name] for name in package_names(version)})
        commit = commit_metadata(folder, version)
        git("update-ref", f"refs/heads/{BRANCH}", commit, "")
        print(f"Seeded local {BRANCH} with {version}. Review before pushing.")


def releases():
    rows = gh("api", "--paginate", f"repos/{os.environ['GH_REPO']}/releases?per_page=100",
              "--jq", ".[] | {tag_name,draft,prerelease} | @json")
    return [json.loads(line) for line in rows.splitlines()]


def upload(tag, version, commit, files):
    if not any(r["tag_name"] == tag for r in releases()):
        gh("release", "create", tag, "--draft", "--prerelease", "--latest=false", "--target", commit,
           "--title", f"Jolt Canary {version}", "--notes-file", "description.md")
    info = release(tag)
    if not info["isPrerelease"] or info["targetCommitish"] != commit or info["tagName"] != tag:
        raise ValueError(f"Refusing to reuse unrelated release {tag}")
    if info["isDraft"]:
        remote = assets(info)
        changed = [path for path, sha in files.items() if remote.get(path.name) != sha]
        # Only the unpublished draft may be repaired. A retry usually has the same packages but a new signature.
        if changed:
            gh("release", "upload", tag, *changed, "--clobber")
        if assets(release(tag)) != {path.name: sha for path, sha in files.items()}:
            raise ValueError(f"Draft {tag} has incomplete or incorrect assets")
        gh("release", "edit", tag, "--draft=false", "--prerelease", "--latest=false")
    info = release(tag)
    if info["isDraft"] or not info["isPrerelease"]:
        raise ValueError(f"{tag} was not published as a pre-release")
    actual = gh("api", f"repos/{os.environ['GH_REPO']}/git/ref/tags/{tag}", "--jq", ".object.sha")
    if actual != commit:
        raise ValueError(f"{tag} does not point at {commit}")
    return assets(info)


def publish(repository, version, base):
    head, previous = current()
    commit = git("rev-parse", "HEAD")
    tag = tag_for(version)
    if previous["version"] == version and previous["commit"] == commit:
        return
    if head != base or version_key(version) <= version_key(previous["version"]):
        raise ValueError("Canary advanced since planning this run")
    packages, folder = Path("packages"), Path("feed")
    checksums = {path.name: digest(path) for path in packages.iterdir()}
    feed = validate(folder, repository, tag, checksums)
    if feed["version"] != version or feed["commit"] != commit:
        raise ValueError("Feed does not match this build")
    files = {packages / name: sha for name, sha in checksums.items()}
    files.update({folder / name: digest(folder / name) for name in METADATA})
    remote = retry(lambda: upload(tag, version, commit, files))
    if set(remote) != set(checksums).union(METADATA) or any(remote[name] != sha for name, sha in checksums.items()):
        raise ValueError(f"Published packages differ from this build for {tag}")
    # On a retry after publication, keep the original signed bytes and date.
    with tempfile.TemporaryDirectory() as tmp:
        published = Path(tmp)
        download_metadata(tag, published, remote)
        offered = validate(published, repository, tag, checksums)
        if offered != {**feed, "date": offered["date"]}:
            raise ValueError(f"Published feed differs from this build for {tag}")
        new = commit_metadata(published, version, head)
    # A concurrent publisher has the same parent. A normal push refuses to overwrite its work.
    retry(lambda: git("-c", "credential.helper=", "-c", "credential.helper=!gh auth git-credential",
                      "push", "origin", f"{new}:refs/heads/{BRANCH}"))


def prune(version):
    # Only releases in our tag namespace, never drafts, future versions, stable or the legacy rolling release.
    if current()[1]["version"] != version:
        raise ValueError("Only prune after advancing canary-feed")
    number = version_key(version)[-1]
    candidates = []
    for item in releases():
        tag = item["tag_name"]
        match = TAG.fullmatch(tag)
        if match and item["prerelease"] and not item["draft"] and int(match[1]) < number:
            candidates.append((int(match[1]), tag))
    for _, tag in sorted(candidates, reverse=True)[4:]:
        gh("release", "delete", tag, "--cleanup-tag", "--yes")


if __name__ == "__main__":
    command, *args = sys.argv[1:]
    if command == "plan":
        plan(*args)
    elif command == "seed":
        seed(os.environ["GH_REPO"])
    elif command == "publish":
        publish(os.environ["GH_REPO"], *args)
    elif command == "prune":
        prune(*args)
    else:
        sys.exit("Expected seed, plan NUMBER, publish VERSION BASE or prune VERSION")
