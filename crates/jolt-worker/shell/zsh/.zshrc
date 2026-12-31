# Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
# Modified by the Jolt authors: copied from plugins/terminal/resources/shell-integrations/zsh/zdotdir/.zshrc.

# See doc in .zshenv for how Jolt injects itself into Zsh startup process.

# HISTFILE is set to `${ZDOTDIR:-$HOME}/.zsh_history` in /etc/zshrc when ZDOTDIR
# pointed to an internal Jolt directory, so the HISTFILE variable is set incorrectly.
# Correct it before sourcing the original .zshrc as user configuration may depend on it.
HISTFILE="${JOLT_ORIGINAL_ZDOTDIR:-$HOME}/.zsh_history"

JOLT_ORIGINAL_FILENAME_TO_SOURCE='.zshrc'
builtin source "$JOLT_ZSH_DIR/source-original.zsh"

# Restore original ZDOTDIR. Once ZDOTDIR is restored, further user configuration files are
# sourced normally by Zsh. At this point, only .zlogin remains, so it's read directly by Zsh.
if [[ -n "${JOLT_ORIGINAL_ZDOTDIR-}" ]]; then
  ZDOTDIR="$JOLT_ORIGINAL_ZDOTDIR"
  builtin unset 'JOLT_ORIGINAL_ZDOTDIR'
else
  # defaults ZDOTDIR to HOME
  builtin unset 'ZDOTDIR'
fi

if [[ -f "${JOLT_ZSH_DIR}/integration.zsh" ]]; then
  builtin source "${JOLT_ZSH_DIR}/integration.zsh"
fi
