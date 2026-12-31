# Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
# Modified by the Jolt authors: copied from plugins/terminal/resources/shell-integrations/zsh/zdotdir/.zlogin.

# See doc in .zshenv for how Jolt injects itself into Zsh startup process.

# Actually, this file is not expected to be be read, as ZDOTDIR is restored to its
# original value in the Jolt's .zshrc and Jolt always starts Zsh in an interactive
# mode, a behavior that, according to the documentation, cannot be modified afterward:
#
# INTERACTIVE shell state option (https://zsh.sourceforge.io/Doc/Release/Options.html)
#  "The value of this option can only be changed via flags supplied at invocation of
#  the shell. It cannot be changed once zsh is running."
#
# However, just in case, let's take a safety net and proxy .zlogin.

if [[ -n "${JOLT_ORIGINAL_ZDOTDIR-}" ]]; then
  ZDOTDIR="$JOLT_ORIGINAL_ZDOTDIR"
  builtin unset 'JOLT_ORIGINAL_ZDOTDIR'
else
  # defaults ZDOTDIR to HOME
  builtin unset 'ZDOTDIR'
fi

JOLT_ORIGINAL_FILENAME_TO_SOURCE='.zlogin'
builtin source "$JOLT_ZSH_DIR/source-original.zsh"
