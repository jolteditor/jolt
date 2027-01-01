# Distribution

How Jolt gets onto people's machines and stays up to date. So far there are the builds and tests in
`.github/workflows/ci.yml`, the updater without its UI in `crates/jolt-update`, the packages in `packaging`, and the
workflows that [make releases](#making-a-release). Nothing is released yet: the rest is a plan.

## Decisions

- **No paid certificates for now.** macOS and Windows builds are not signed with a developer identity,
  so the first launch needs an approval (see [Unsigned builds](#unsigned-builds)).
- **Jolt has its own updater.** Jolt is one executable with its icons, fonts and plugins inside, so
  replacing it is simple, and the update UI is IntelliJ's. A framework such as Velopack would add its
  own package format and a .NET build tool, and still leave the signature check and the UI to us.
- **Standard tools make the installers.** Only the updater is ours.
- **An install updates itself only if it was packaged to.** Anything else is left to whatever
  installed it (see [Who updates an install](#who-updates-an-install)).
- **GitHub Releases hosts the files, jolteditor.com the addresses.** Installed copies and scripts only know
  addresses under our own domain, so the files can move without stranding anyone.

## Names

These can't change after the first release: macOS, Linux desktops and winget know the app by them.

| What | Name |
|---|---|
| macOS bundle identifier, Linux app ID and `.desktop` file | `com.jolteditor.Jolt` |
| The same for [canary](#channels), installed beside the stable version | `com.jolteditor.JoltCanary` |
| winget package | `JoltEditor.Jolt` |
| Update feeds | `https://updates.jolteditor.com/stable.json` and `canary.json` |
| Install scripts | `https://updates.jolteditor.com/install.sh` and `install.ps1` |

The domain has to be kept: whoever holds it controls the install scripts. It can't push an update, which
needs our signature.

### Hosting the feeds and scripts

- **They have a subdomain of their own.** The feeds' address is built into every installed copy, so changes to the
  website must not be able to break it. The website shows the install commands to copy.
- **Cloudflare Pages serves it**, since the domain's DNS is at Cloudflare. It costs nothing at this size and lets us set
  how long files are cached (`_headers`): a few minutes, so that a release shows up soon. GitHub Pages would do as well,
  but doesn't document a way to set that.
- **It has a repository of its own, [jolteditor/updates](https://github.com/jolteditor/updates),** with the install scripts
  and redirects, whose README tells how it is hosted.
- **Stable** redirects to GitHub's [latest full release](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases).
  **Canary** redirects to `canary.json` and `canary.txt` on the [canary-feed branch](https://github.com/jolteditor/jolt/tree/canary-feed).
  The addresses in installed copies stay the same. Neither channel needs a new Pages deployment per build or a Worker to find
  the current release. Downloads use the exact release tag, so a cached feed still leads to the files it describes.
- **The DNS record is "DNS only", not proxied.** Cloudflare's Bot Fight Mode may challenge programs that aren't browsers,
  covers the whole domain and
  [can't be skipped for one address](https://developers.cloudflare.com/bots/get-started/bot-fight-mode/) on the free
  plan. Neither the updater nor `curl` can answer a challenge. A Pages site behind a DNS-only record
  [doesn't get the domain's HTTP settings](https://developers.cloudflare.com/pages/configuration/custom-domains/).
- **Downloads stay on GitHub Releases.** Pages takes files of up to 25 MiB. If they have to move, Cloudflare R2 charges
  nothing for traffic.
- **The apt and dnf repository** has a subdomain and a repository of its own too: packages.jolteditor.com, made by
  [jolteditor/packages](https://github.com/jolteditor/packages) ([below](#apt-and-dnf)).

Cloudflare suggests Workers over Pages for new sites. Pages is simpler here because of the DNS-only record, and as the
address is ours, moving later changes nothing for installed copies.

## Channels

| | Stable | Canary |
|---|---|---|
| Version | `0.1.0` | `0.2.0-canary.142`: the next stable version, which is in `Cargo.toml`, and a number that goes up |
| Made from | A tag that we push | Each commit on `master` that passes the tests |
| Released | When we publish it | By itself |

- **They are two apps**, "Jolt" and "Jolt Canary", with settings and an icon of their own. A canary can't spoil the stable version, and
  nobody changes channels with an update, which would bring settings of a newer version to an older one.
- **Stable versions:** the last number goes up for fixes alone, the middle one for anything new. After a release, the
  version in `Cargo.toml` goes to the next one.
- **There is no beta.** It would need testers, and a name, key and feed of its own. The release tools refuse other
  versions than these two kinds: `0.2.0-beta.1` would go to everyone who has the stable version.
- **Bun does it the same way**, and calls builds of every commit canary too.

## Packages

| Platform | Package | Installs to | Updated by |
|---|---|---|---|
| macOS arm64 | `.dmg`, and a script that installs the same app | `/Applications` | Jolt |
| macOS | Homebrew cask in our own tap | `/Applications` | Jolt, with Homebrew keeping track |
| Windows x64, arm64 | Installer made with NSIS, for the current user | `%LOCALAPPDATA%\Programs\Jolt` | Jolt |
| Windows x64, arm64 | winget, with the same installer | The same | Jolt, with winget keeping track |
| Linux x64, arm64 | `.tar.gz`, and a script that installs it | `~/.local/share/jolt` | Jolt |
| Linux x64, arm64 | `.deb` and `.rpm` from our own repositories | `/usr` | The package manager |
| Linux x64, arm64 | AUR, `jolt-bin` | `/usr` | The package manager |

There is no package for Intel Macs. The x64 installer works on Windows 11 for ARM too, where Windows translates the program,
but the install script chooses the arm64 one there.

### Making them

| File in `packaging` | What it does |
|---|---|
| `macos.sh`, `windows.ps1`, `linux.sh` | Make the packages from a release build. The version is the one the program tells, and with `-canary` in it the package is Jolt Canary |
| `licenses.sh` | Collects the licenses that come with Jolt. It stops at a crate whose license `about.toml` doesn't accept |
| `install-zig.sh` | Installs the version of Zig that `zig-version` names on a computer of GitHub's |
| `worker.sh` | Builds the worker for servers, which is in every Jolt, see `docs/remote.md`. Needs Zig in the version that `zig-version` names. `try-worker.sh` starts it |
| `test_update.py` | Installs a version with the script from [jolteditor/updates](https://github.com/jolteditor/updates), lets it update itself, and offers it one that doesn't start. Only for CI |
| `icon/make.swift` | Draws the icons and writes the files in `icon`: `jolt`, lines of code that form a bolt, and `jolt-canary`, the same bolt with a border and a bird. Sizes up to 64 px are fitted to whole pixels, and 16 and 20 px have a wider bolt. The same files are in [jolteditor/brand](https://github.com/jolteditor/brand) |
| `icon/stacked-on-black.png` | The logo from [jolteditor/brand](https://github.com/jolteditor/brand), which `windows.ps1` draws for the installer's last page, once for each scale of the screen |

`.github/workflows/packages.yml` makes them all, tries them on each system and keeps them for a week. It publishes
nothing. The test of a whole update needs two more builds of Jolt, so it runs for stable versions and when the packages or
the updater change, but not for each canary. Only what is released has the slow, optimized build. For trying the packages
there is the profile `packaging`, which is much quicker to build.

- **The version is in one crate** (`JOLT_VERSION` when building, or else the one in `Cargo.toml`), so another version
  of the same source only builds that crate again.
- **The install scripts read a list**, `stable.txt` or `canary.txt` beside the feeds, since a shell can't read JSON. It
  has a line for each platform: `macos-aarch64 <SHA-256> <address>`. It isn't signed. It comes from the same server as
  the script, so a signature would prove nothing more.
- **The Windows installer keeps to its own files.** Uninstalling leaves other files in the folder, and the settings.
- **A canary package sorts before its release** in apt and dnf, as `0.3.0~canary.142`.

NSIS rather than Inno Setup, because Inno Setup asks commercial users to buy a license.

### The command

`jolt`, and `jolt-canary` for canary, opens folders and files from a terminal (`docs/features.md`, "Opening from outside").

| Install | Where the command is |
| --- | --- |
| Homebrew | Homebrew links to `Contents/Resources/bin` in the app |
| `install.sh` on macOS | A link in `/usr/local/bin` where the user may write there, else in `~/.local/bin` |
| Disk image | `Contents/Resources/bin` in the app, which the user adds to the `PATH` (Tools, Create Command-Line Launcher) |
| Windows | `bin` in the install, which the installer adds to the user's `PATH` |
| `install.sh` on Linux | A link in `~/.local/bin` |
| apt and dnf | `/usr/bin` |

- **On Windows it is a program of its own** (`crates/jolt-command`): a terminal doesn't wait for a program without a console, nor
  show what it writes. It also changes the `PATH`, as strings in NSIS end at 1024 characters, where a long `PATH` would be cut off.
- **The installer adds it to the `PATH` once.** Who takes it out again keeps it that way through updates. Uninstalling removes it.

## Who updates an install

An updater that replaces files a package manager owns leaves that manager with wrong records: it
reports changed files, or puts the old version back. So Jolt has to know how it was installed.

### The install record

Every package carries a small file, `install.json`, that says who updates it:

```json
{ "updates": "self" }
{ "updates": "external", "manager": "apt", "command": "sudo apt update && sudo apt install jolt" }
```

- **No record means no self-update.** Builds from source, and packages made by people we don't know
  of, are then safe without having to turn anything off.
- **It sits with the executable** (`Contents/Resources` in the macOS app, the executable's folder
  elsewhere), not in the settings folder. Someone can have two installs, and a record in a shared
  place could describe the other one. cargo-dist's updater keeps its receipt in the settings folder,
  and so has to compare the receipt's path with the running program's.
- **It is data, not a build option**, so every package holds the same executable. Packagers can name
  their own manager without patching or rebuilding. (rustup uses a build option,
  `no-self-update`.)

Two checks come on top:

- Snap and Flatpak are recognized as IntelliJ does it (`ExternalUpdateManager.java`: the path under
  `/snap`, the `FLATPAK_ID` variable), whatever the record says.
- Before downloading, Jolt checks that it can write to the install's folder, as rustup does. If not,
  it says so and links to the download page. It doesn't ask for an administrator's password.

### What the user sees

As in IntelliJ, an install that something else updates does not look for new versions
(`UpdateChecker.kt`). The Updates settings page shows "IDE updates are managed externally by {0}"
instead of its check box and channel (`UpdateSettingsConfigurable.kt`), and Check for Updates names
the manager and its command, as IntelliJ does for Snap (`NoUpdatesDialog.java`).

### Homebrew and winget: both ways work

Jolt updates itself there too, rather than only saying that there is a new version:

- **It is what people get from other editors.** The casks of VS Code, Zed, Sublime Text and IntelliJ IDEA
  are all marked as updating themselves.
- **Updating through Homebrew costs an approval each time** while builds are unsigned (below). Jolt's own
  updates should not.
- **winget lags behind**: each version needs a pull request that Microsoft checks. A notice to run
  `winget upgrade` could come before winget has the version.

Nothing is installed without asking: Jolt downloads the update and offers to restart. Whoever prefers the
package manager can turn the check off in Settings, and `brew upgrade` and `winget upgrade` keep working.

### Homebrew

- **The cask declares `auto_updates true`**, Homebrew's flag for apps that update themselves. `brew upgrade`
  then compares the version of the installed app: it skips an app that is as new as the cask, and
  upgrades one that is older ([FAQ](https://docs.brew.sh/FAQ)). The version in `Info.plist` therefore
  has to be right.
- **The tap updates itself** with a workflow of its own, which this repository starts after each release
  ([below](#the-other-repositories)).
- **Both apps are in the one tap**, as the casks `jolt` and `jolt-canary`.
- **The full name is enough:** `brew install --cask jolteditor/tap/jolt-canary` adds the tap and
  [trusts this one cask](https://docs.brew.sh/Tap-Trust).
- **The app can't tell that Homebrew installed it.** Homebrew moves it to `/Applications`, so it is
  the same app in the same place as from the `.dmg`. IntelliJ looks for `/homebrew/` in the path,
  which doesn't match there. With `auto_updates` it makes no difference: both update themselves.
- **It has to be our own tap** (`jolteditor/homebrew-tap`). The official one takes only apps that
  [pass Gatekeeper](https://docs.brew.sh/Acceptable-Casks), which needs a paid certificate.
- **Homebrew marks downloads as quarantined**, so the first launch needs the same approval as the
  `.dmg`. After `brew upgrade` it carries the approval over only if the new version meets the old one's
  signing requirement (`cask/upgrade.rb`, `quarantine_release_decision`). An ad-hoc signature's
  requirement is the hash of that one build, so every upgrade would ask again. With
  [our own certificate](#our-own-certificate-on-macos) the new version meets it.

### winget

- **The manifest sets `UpgradeBehavior: install`**, as Zed's does: `winget upgrade` runs the new installer over
  the old version. There is also `RequireExplicitUpgrade`, for
  [packages that upgrade themselves](https://github.com/microsoft/winget-pkgs/blob/master/doc/manifest/schema/1.10.0/installer.md),
  which leaves them out of `winget upgrade --all`. Neither Zed nor VS Code sets it, and we have no reason
  to: both ways end in the same install.
- **Updates run the installer**, which writes the new version to the registry's uninstall entry.
  winget matches installs by that entry. An updater that only replaced the executable would leave the
  old version there, and winget would keep offering an update that is already installed.
- **Open:** winget's documentation doesn't say whether it accepts unsigned installers. Submitting one
  will tell.

### apt and dnf

- **Never self-update.** The files belong to root and the package database.
- **One repository for all of the organization's projects**, made by [jolteditor/packages](https://github.com/jolteditor/packages),
  whose README tells how. People add it once, and later projects such as Hangar are in it for them too. So it isn't part of
  Jolt's releases.
- **Two lists, stable and canary**, both in the one file that people add. A canary never changes the list that stable users
  depend on.
- **It takes the packages from the releases on GitHub**, when this repository starts its workflow
  ([below](#the-other-repositories)). For some minutes Jolt may tell of a version that apt and dnf don't have yet.
- **Fedora refuses packages without a signature** of their own
  ([change](https://fedoraproject.org/wiki/Changes/Enforcing_signature_checking_by_default)), so dnf gets copies that the
  repository has signed. For apt the list is signed.
- **A repository costs nothing**: it is static files signed with an OpenPGP key of our own. The key is inside the file that
  people add (`Signed-By`), which apt knows since Debian 12 and Ubuntu 22.04.

### AUR and other packagers

- The AUR package is `jolt-bin`, since packages of prebuilt programs need the `-bin` suffix. Its
  record names pacman.
- Nix and other distributions build from source and get no record, so they don't self-update. The
  packaging notes should say how to add a record, for the message to name their manager.

### Not planned

- **Snap and Flatpak:** their sandboxes get between an editor and the compilers, language servers and
  shells it runs. Flathub also has to build the app from source without network access, and has rules
  on generated code; read its
  [requirements](https://docs.flathub.org/docs/for-app-authors/requirements) before trying.
- **Microsoft Store:** free, and Microsoft signs the package, so it is the way out if unsigned builds
  turn out to be a problem on Windows. The Store would do the updates.

## Updates

### The feed

Each channel (stable, canary) has a JSON file on updates.jolteditor.com with the channel, version, date, notes, and
each platform's file on GitHub Releases with its size and SHA-256. `Feed` in `crates/jolt-update/src/feed.rs` is its
form. It is served as text inside another JSON object, beside its signature (`Signed`): with a file for each, a copy
kept somewhere on the way could pair a new feed with an old signature.

- **The feed is signed** with a key of our own (minisign, which Tauri's updater uses too). minisign 2 makes
  keys that quantum computers can't break either (SLH-DSA) unless told otherwise. As copies trust a key for years, ours should
  be of that kind. With no
  developer certificate this is the only proof that an update is ours, so it is in from the first
  release. Jolt has the public keys built in.
- **The version and channel are inside what is signed**, and Jolt refuses a version that isn't newer
  than its own. A signature on the file alone would let someone serve an old release, which has a
  genuine signature, to bring back a fixed bug.
- **Each channel has its own key, and there is a spare** whose private half is kept offline. Installed
  copies trust only the keys they were built with, so losing the one key would strand them all.

### Installing one

1. Look once a day, as IntelliJ does (`UpdateCheckerService.java`), and when asked.
2. Download in the background, except on a metered connection. Check the feed's signature, then the
   file's size and hash.
3. Offer to restart. Nothing is replaced while a Jolt window is open, and another Jolt of the same install has to be
   closed first.
4. Unpack the update beside the install, on Windows in it, and ask it for its version (`jolt --version`). One that
   doesn't run on this system is found out while Jolt is still open.
5. Copy the running executable for the helper, on Windows the whole install too, and run the copy once. All this is done
   while Jolt is still open: virus scanners and macOS look through a new program when it first starts, for many seconds.
   They remember it for the file, also after it was moved.
6. Start the helper, and quit. The helper waits for Jolt to exit, installs the update and starts the new version, which
   opens the same projects. Meanwhile another copy shows a window (`jolt_update::window`). It is a program of its own, so
   that the update goes on if the window can't open or fails. Cancelling puts the old version back.
7. The new version reports to the helper once a window shows. If it exits before that, the helper
   puts the old version back, starts it, and that version doesn't offer the same update again.

| Platform | How the helper installs it |
|---|---|
| macOS | Unpacks next to the app, on the same volume, and swaps the two folders in one step (`renamex_np` with `RENAME_SWAP`). Writing into the running app's files can crash it |
| Windows | Moves the files over the old ones, of which it keeps a copy, then runs the new installer silently for the list of installed apps (`/PLACED`; it also unpacked them, `/UNPACK`) |
| Linux | Unpacks next to the install and renames the folders |

The helper is what makes putting the old version back possible on Windows too. Deno does this from its
launcher, and only on macOS and Linux.

The Jolts of an install and the helper share a folder in the caches folder (`updates/`), with the helper's log,
`update.log`. `crates/jolt-update/tests/installing.rs` goes through whole updates with a stand-in for Jolt. The real one
can be tried with `cargo run -p jolt-update --example serve` and the debug port's `update`.

Still open:

- **macOS may want to be asked** before one app changes another in `/Applications` (App Management, in Privacy &
  Security). Whether it takes the helper for Jolt itself has to be tried with a downloaded, installed app.
- **Going back on Windows** restores the files, but the list of installed programs keeps the version that failed.

### What to port from IntelliJ

The Updates settings page (`UpdateSettingsConfigurable.kt`), the toolbar widget
(`IdeUpdateToolbarWidget.kt`, `IdeUpdateWidgetState.kt`: available, downloading, restart), Check for
Updates (`CheckForUpdateAction.java`, `NoUpdatesDialog.java`) and the update's description
(`UpdateInfoPanel.kt`). Their texts are already in `crates/jolt-actions/upstream`. IntelliJ's patches
(`updater/`) are not needed: Jolt downloads whole versions until their size proves a problem.

## Unsigned builds

- **macOS:** an app downloaded with a browser has to be allowed in System Settings > Privacy & Security.
  The install script should avoid that, since `curl` doesn't mark files as downloaded.
- **Windows:** SmartScreen warns about the installer, and "Run anyway" is behind "More info". Unsigned
  files [earn no lasting reputation](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation),
  so each release warns again. Smart App Control can block Jolt with no way to allow it.
- **With a certificate later:** the updater doesn't depend on one, so adding it doesn't break updates.
  Notarized macOS builds need the hardened runtime, and then probably the
  `com.apple.security.cs.allow-unsigned-executable-memory` entitlement for the plugins' machine code.

### Our own certificate on macOS

Apple silicon runs no program without a signature. The free one, ad-hoc, holds no certificate, so macOS
[can't tell that a new version is the same app](https://developer.apple.com/forums/thread/795739): it may
ask again for access to folders such as Documents after each update, and for approval after `brew upgrade`.

So releases are signed with a certificate we make ourselves. It costs nothing, and an app's designated
requirement, by which macOS knows it, is then the same for every version:

| Signature | Designated requirement | 0.1.1 meets the one of 0.1.0 |
|---|---|---|
| Ad-hoc | `cdhash H"2e15…"`, the hash of that build | No |
| Our certificate | `identifier "…" and certificate leaf = H"e0fc…"` | Yes |

Checked on macOS 27.2 with two versions of the app (`codesign -v -R`), and Jolt starts with that signature.
Still to check: that access to folders and Homebrew's approval do carry over in practice.

- **It doesn't replace Apple's certificate.** Gatekeeper rejects the app as it does an ad-hoc one, so the
  first launch still needs an approval.
- **The certificate and the bundle identifier can't change** without losing the identity. The certificate
  is therefore valid for 30 years, is made once, and has a backup outside GitHub.
- **Whoever has the private key can pass for Jolt** to macOS and use the access people gave it. The key is
  a secret of the release workflow alone.
- **No password or trust setting is needed on the build machine:** `codesign` takes the certificate from a
  temporary keychain, which the workflow deletes afterwards.
- **Moving to Apple's certificate later** changes the identity once.

`packaging/certificate.sh` makes it. Builds that aren't releases are signed with one made for that build alone.

## Making a release

### Stable

1. Write what is new in `CHANGELOG.md`, under `## 0.1.0`. The updater shows it too, and it is part of what is signed.
2. Push a tag, `v0.1.0`. It gives the version, whatever `Cargo.toml` says. `release.yml` makes, signs and tries the
   packages as `packages.yml` does for every change to them, and puts them in a draft of a release with the signed feed.
3. Look at the draft and publish it. updates.jolteditor.com leads to it from then on.
4. Raise the version in `Cargo.toml`, so that canaries have the next one's.

A version that turns out bad is followed by a newer one: the updater takes no older version. Until then, marking it as a
pre-release on GitHub stops offering it, and the one before it is the latest again.

The `.deb` and `.rpm` are in the release for [jolteditor/packages](https://github.com/jolteditor/packages), which takes them from
there. Someone who installs one by hand gets no updates.

### Canary

`canary.yml` follows successful CI runs on `master`. Only one Canary runs at a time. Of the runs waiting for it,
only the newest goes next. `packaging/canary.py plan` compares the source with the commit in the last feed. Changes to
only docs, the logo or workflows wait for the next build. A missing or unreadable feed stops publication.

1. Build the packages. For version `0.2.0-canary.313` the tag is `canary-0.2.0-313`. The signed feed, installer list and
   release notes link to that specific tag. The notes include commit subjects since the previous Canary.
2. Create a draft pre-release for the tested commit. Check GitHub's SHA-256 digests for all ten packages and all three
   metadata files before publishing. Only drafts can have their files replaced. A retry skips matching uploads.
3. Publish as a pre-release, leaving Latest for stable. Check the tag, download the three metadata files again and verify
   the signature, URLs and hashes. A retry can resume here if the pre-release already exists.
4. Advance `canary-feed` with one fast-forward push containing exactly `canary.json`, `canary.txt` and `SHA256SUMS`.
   This is when the updater, scripts and package managers start offering the new version. The branch has its own history
   and uses the workflow's existing token. A failed push leaves the previous feed available. A stale run cannot replace
   a newer feed. GitHub may cache each public file independently for several minutes.
5. Keep the newest five versioned pre-releases and their tags for downloads already in progress. Cleanup is best effort.
   The original rolling release, drafts and stable releases are outside automatic cleanup. Notify the other repositories.

If a run fails, rerun the failed jobs while the package artifacts are available. Once a release is public, a different
build needs a new version. If the notification job alone failed, rerun just that job. For local publication tests run
`python3 -B -m unittest discover -s packaging -p test_canary.py`. These use a temporary Git remote and simulate Releases.

#### Migrating the rolling Canary

1. Let the last rolling build finish and keep the channel quiet during the switch. From a checkout with the new tooling,
   run `cargo build --locked -p jolt-update --example release` and
   `GH_REPO=jolteditor/jolt python3 packaging/canary.py seed`. This verifies the rolling release and creates a local
   orphan branch without switching checkouts. Skip this step if already seeded. Compare `git show canary-feed:canary.json`
   with the current rolling feed before proceeding.
2. Push `git push origin refs/heads/canary-feed` once. Check the raw GitHub URLs for all three files against the seed.
   Publish the changes to `updates`, `website`, `packages` and `homebrew-tap`. Check both public Canary endpoints.
   The seed still points at the rolling release, so the existing cask and Linux packages continue to work.
3. Deploy the Jolt workflow on `master` last. The first new build switches the feed to its own release. Verify
   the public feed after caches expire, the Homebrew cask and both Linux lists before retiring the old rolling release.
   Leave its files available while older clients and package lists can still reference them.

### The other repositories

After a release, `canary.yml` and `published.yml` start the workflows of
[jolteditor/packages](https://github.com/jolteditor/packages) and
[jolteditor/homebrew-tap](https://github.com/jolteditor/homebrew-tap), which look for the new version themselves
(`packaging/tell.sh`). `published.yml` also does that when a stable release is taken back.

- **The token can only start and stop workflows** in those two repositories, not change anything in them.
- **It expires after a year at most.** Then that job fails, and GitHub sends a mail. Everything else is out by then: put a new
  token in both environments and run the job again.
- **Not a schedule**, as GitHub turns those off after 60 days without a commit.

### To set up once

1. **The certificate:** `packaging/certificate.sh new FILE`. Commit `packaging/certificate.crt`, which is public. Done.
2. **The feeds' keys:** `cargo run -p jolt-update --example release -- key FILE` for stable, for canary and for the spare.
   The public halves that it prints go in `crates/jolt-update/src/feed.rs`. Done.
3. **The secrets**, each the contents of a file, in two environments in the repository's settings. So a workflow on
   `master` can't get at the stable feed's key:
   - `release`, only for tags `v*`: `MACOS_CERTIFICATE` and `STABLE_FEED_KEY`.
   - `canary`, only for the branch `master`: `MACOS_CERTIFICATE` and `CANARY_FEED_KEY`.
   - Both: `PACKAGES_TOKEN`, a fine-grained token for the repositories `packages` and `homebrew-tap` of the organization, with
     the permission "Actions: read and write" and no other.
   Done. The token expires in December 2027.
4. **Backups** of all four files outside GitHub, which doesn't show secrets again. The spare key is nowhere else.
5. **The variable `CANARY`** with the value `on`, also in the settings. Without it there are no canaries. Done.
6. **updates.jolteditor.com and packages.jolteditor.com** at Cloudflare, as the READMEs of jolteditor/updates and
   jolteditor/packages tell. Done.
7. **The `canary-feed` branch** must exist before the first versioned Canary. See [the migration](#migrating-the-rolling-canary).

## Remaining checks

- **A welcome screen.** Without a project on the command line, Jolt opens the last one, or asks for a folder if there is
  none.
- **Linux with a graphics card.** Jolt was only tried in a virtual machine that draws without one (`docs/features.md`, "Linux: Wayland
  and X11").
- **Ubuntu 22.04.** The window stays empty with its software renderer (Mesa 23.2). It isn't known whether a graphics card
  helps. Debian 13, Ubuntu 24.04 and Fedora are fine.

## Order of work

1. Builds and tests on all three platforms. Done.
2. Packages that update themselves, tested with an update from one version to the next on each
   platform, including one that fails to start. Done.
3. The items above.
4. Preview releases: canaries. Done.
5. The update UI. Done.
6. Homebrew, apt and dnf. Done for stable and Canary.
7. winget and AUR, after the first stable version.

From step 4 on, CI installs the previous release and updates it to the new one on every platform before
a release is published. A broken updater can't be fixed by an update.
