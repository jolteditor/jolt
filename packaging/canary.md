The newest changes, released automatically once their tests pass. Jolt Canary is an app of its own: it installs beside Jolt, has its own settings and updates itself.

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

With apt, for Debian 12, Ubuntu 22.04 and newer on x86-64. Updates come with those of the system:

```sh
sudo curl -fsSL -o /etc/apt/sources.list.d/jolteditor.sources https://packages.jolteditor.com/jolteditor.sources
sudo apt update
sudo apt install jolt-canary
```

With dnf, for Fedora on x86-64:

```sh
sudo curl -fsSL -o /etc/yum.repos.d/jolteditor.repo https://packages.jolteditor.com/jolteditor.repo
sudo dnf install jolt-canary
```

A `.deb` or `.rpm` that is downloaded from here and installed by hand gets no updates.

The newest version is @VERSION@, made from @COMMIT@. The files of older ones are below too.
