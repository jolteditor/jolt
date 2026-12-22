# Bundled action descriptors

The files under this folder are copied unmodified from intellij-community (Copyright 2000-2026
JetBrains s.r.o. and contributors, Apache License 2.0) at their upstream paths, at the commit
recorded in `/upstream.lock`: the platform's action descriptors (module XML files with `<actions>`
sections), the message bundles their texts come from, and the default and macOS keymaps. Don't edit
them here: run `scripts/sync-upstream.sh`.

`plugins.txt` isn't copied: `scripts/plugin-descriptors.py` writes it, from the descriptors of the
plugins the files belong to.
