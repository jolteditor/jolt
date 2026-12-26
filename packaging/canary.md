The newest changes, released automatically once their tests pass. Jolt Canary is an app of its own: it installs beside Jolt, has its own settings and updates itself.

macOS and Linux:

```sh
curl -fsSL https://updates.jolteditor.com/install.sh | JOLT_CHANNEL=canary sh
```

Windows:

```powershell
$env:JOLT_CHANNEL = 'canary'; irm https://updates.jolteditor.com/install.ps1 | iex
```

The newest version is @VERSION@, made from @COMMIT@. The files of older ones are below too.
