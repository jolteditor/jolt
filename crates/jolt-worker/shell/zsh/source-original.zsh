# Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
# Modified by the Jolt authors: copied from plugins/terminal/resources/shell-integrations/zsh/zdotdir/source-original.zsh.

# This is a helper script for loading Zsh user configuration files in the global scope.
# How to use it: 
# 1. Set JOLT_ORIGINAL_FILENAME_TO_SOURCE to the name of the configuration file to load.
# 2. Source this script to load the file in the global Zsh scope.

# We are in the global scope => prefix variables with `JOLT_`.

JOLT_ORIGINAL_FILE="${JOLT_ORIGINAL_ZDOTDIR:-$HOME}/$JOLT_ORIGINAL_FILENAME_TO_SOURCE"

if [[ -f "$JOLT_ORIGINAL_FILE" ]]; then
  # prevent recursion, just in case
  if [[ "$ZDOTDIR" != "${JOLT_ORIGINAL_ZDOTDIR:-$HOME}" ]]; then
    JOLT_ZDOTDIR_COPY="$ZDOTDIR"

    # Correct ZDOTDIR before sourcing the user's file as it might rely on the value of ZDOTDIR.
    if [[ -n "$JOLT_ORIGINAL_ZDOTDIR" ]]; then
      ZDOTDIR="$JOLT_ORIGINAL_ZDOTDIR"
    else
      builtin unset ZDOTDIR # defaults ZDOTDIR to HOME
    fi

    builtin source "$JOLT_ORIGINAL_FILE"

    # ZDOTDIR might be changed by the user config
    if [[ -n "$ZDOTDIR" ]]; then
      JOLT_ORIGINAL_ZDOTDIR="$ZDOTDIR"
    else
      builtin unset JOLT_ORIGINAL_ZDOTDIR
    fi

    # Set back to the Jolt location to continue injecting Jolt shell integration.
    ZDOTDIR="$JOLT_ZDOTDIR_COPY"
  fi
fi

builtin unset JOLT_ORIGINAL_FILE
builtin unset JOLT_ZDOTDIR_COPY
builtin unset JOLT_ORIGINAL_FILENAME_TO_SOURCE
