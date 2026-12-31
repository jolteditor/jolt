# Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
# Modified by the Jolt authors: copied from plugins/terminal/resources/shell-integrations/zsh/zdotdir/.zshenv.

# This is an entry point of Jolt Zsh shell integration.
# The goal is to source `zsh-integration.zsh` file after sourcing the user's ~/.zshrc.
# This ensures that Jolt's `precmd` hook is appended last to the `precmd_functions`
# array and therefore executed last. This allows control over the PS1 environment
# variable from the `precmd` hook even if other `precmd` hooks are also modifying it.

# According to http://zsh.sourceforge.net/Doc/Release/Files.html, zsh startup configuration files are read in this order:
# 1. /etc/zshenv
# 2. $ZDOTDIR/.zshenv
# 3. /etc/zprofile (if shell is login)
# 4. $ZDOTDIR/.zprofile (if shell is login)
# 5. /etc/zshrc (if shell is interactive)
# 6. $ZDOTDIR/.zshrc (if shell is interactive)
# 7. /etc/zlogin (if shell is login)
# 8. $ZDOTDIR/.zlogin (if shell is login)
#
# If ZDOTDIR is unset, HOME is used instead.

# Jolt launches zsh with a custom ZDOTDIR pointing to the parent directory of this file
# in order to source `zsh-integration.zsh` from the custom .zshrc.
# However, using a custom ZDOTDIR prevents the user's configuration files
# (~/.zshenv, ~/.zprofile, ~/.zshrc, ~/.zlogin) from being read.
# To address this, each user's configuration file is sourced manually from its custom counterpart.

# This file is read, because Jolt launches zsh with custom ZDOTDIR.

# Implementation notes on safe shell scripting:
# * Use `builtin` prefix to avoid accidentally calling user-defined functions / aliases.
# * Use ${var-default} or ${var:-default} to not fail in configurations with `setopt nounset`.
# * Use "${var}" to preserve whitespaces, ${var} will be split into words in configurations with `setopt sh_word_split`.

JOLT_ORIGINAL_FILENAME_TO_SOURCE='.zshenv'
builtin source "$JOLT_ZSH_DIR/source-original.zsh"
