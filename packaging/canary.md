Built from the latest changes. Jolt Canary updates automatically and can be installed alongside Jolt.

## Download @VERSION@

| System | Files |
|---|---|
| macOS, Apple silicon | [.dmg](https://github.com/jolteditor/jolt/releases/download/canary/jolt-@VERSION@-macos-aarch64.dmg) |
| Windows, x86-64 | [.exe](https://github.com/jolteditor/jolt/releases/download/canary/jolt-@VERSION@-windows-x86_64.exe) |
| Windows, ARM | [.exe](https://github.com/jolteditor/jolt/releases/download/canary/jolt-@VERSION@-windows-aarch64.exe) |
| Linux, x86-64 | [.deb](https://github.com/jolteditor/jolt/releases/download/canary/jolt-@VERSION@-linux-x86_64.deb), [.rpm](https://github.com/jolteditor/jolt/releases/download/canary/jolt-@VERSION@-linux-x86_64.rpm), [.tar.gz](https://github.com/jolteditor/jolt/releases/download/canary/jolt-@VERSION@-linux-x86_64.tar.gz) |
| Linux, ARM | [.deb](https://github.com/jolteditor/jolt/releases/download/canary/jolt-@VERSION@-linux-aarch64.deb), [.rpm](https://github.com/jolteditor/jolt/releases/download/canary/jolt-@VERSION@-linux-aarch64.rpm), [.tar.gz](https://github.com/jolteditor/jolt/releases/download/canary/jolt-@VERSION@-linux-aarch64.tar.gz) |

Built from [this commit](https://github.com/jolteditor/jolt/commit/@COMMIT@). A `.deb` or `.rpm` installed by hand doesn't update automatically.

## Install from a terminal

macOS and Linux:

```sh
curl -fsSL https://updates.jolteditor.com/install.sh | JOLT_CHANNEL=canary sh
```

Windows:

```powershell
$env:JOLT_CHANNEL = 'canary'; irm https://updates.jolteditor.com/install.ps1 | iex
```

With Homebrew, for Macs with Apple silicon:

```sh
brew install --cask jolteditor/tap/jolt-canary
```

With apt, for Debian 12 or later and Ubuntu 22.04 or later, on x86-64 and ARM. Updated by apt:

```sh
sudo curl -fsSL -o /etc/apt/sources.list.d/jolteditor.sources https://packages.jolteditor.com/jolteditor.sources
sudo apt update
sudo apt install jolt-canary
```

With dnf, for Fedora on x86-64 and ARM. Updated by dnf:

```sh
sudo curl -fsSL -o /etc/yum.repos.d/jolteditor.repo https://packages.jolteditor.com/jolteditor.repo
sudo dnf install jolt-canary
```

The files of the latest five versions are below.
