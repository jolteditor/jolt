# Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
# Modified by the Jolt authors: copied from plugins/terminal/resources/shell-integrations/zsh/command-block-support-reworked.zsh.

[ -z "${JOLT_SHELL_INTEGRATION:-}" ] && builtin return 0
builtin unset 'JOLT_SHELL_INTEGRATION'

# Do not source our shell integration when PowerLevel10K plugin is available
# because it will work incorrectly until IJPL-178955 is fixed.
[ -n "${P9K_VERSION:-}" ] && builtin return 0

__jolt_encode_slow() {
  local out=''
  # Use LC_CTYPE=C to process text byte-by-byte and
  # LC_COLLATE=C to compare byte-for-byte. Ensure that
  # LC_ALL and LANG are not set so they don't interfere.
  builtin local i hexch LC_CTYPE=C LC_COLLATE=C LC_ALL= LANG=
  builtin local value="$1"
  for ((i = 1; i <= ${#value}; ++i)); do
    builtin printf -v hexch "%02X" "'$value[i]"
    out+="$hexch"
  done
  builtin print -r "$out"
}

# Encodes the string passed as the first parameter to hex.
__jolt_encode() {
  builtin local value="$1"
  if builtin whence od > /dev/null && builtin whence sed > /dev/null && builtin whence tr > /dev/null; then
    builtin printf "%s" "$value" | builtin command od -v -A n -t x1 | builtin command sed 's/ *//g' | builtin command tr -d '\n'
  else
    __jolt_encode_slow "$value"
  fi
}

__jolt_command_preexec() {
  builtin local entered_command="$1"
  # OSC 133;C: the end of the input and the start of the command output.
  builtin printf '\e]133;C\a\e]1341;command_started;command=%s\a' "$(__jolt_encode "$entered_command")"

  __jolt_command_running="1"
  # Restore the original prompt, our integration will be injected back after command execution in `__jolt_update_prompt`.
  PS1="$__jolt_original_ps1"
}

__jolt_command_precmd() {
  # Should be always the first line in the function!
  builtin local LAST_EXIT_CODE="$?"

  if [[ -z "${__jolt_initialized-}" ]]; then
    # As `precmd` is executed before each prompt, for the first time it is called after
    # all rc files have been processed and before the first prompt is displayed.
    # So, here it finishes the initialization block, not a user command.
    __jolt_initialized=1
    builtin printf '\e]1341;initialized;current_directory=%s\a' "$(__jolt_encode "$PWD")"
    __jolt_update_prompt
    builtin return
  fi

  builtin local current_directory="$PWD"
  # OSC 133;D: the end of the command, with its exit code.
  builtin printf '\e]133;D;%s\a\e]1341;command_finished;exit_code=%s;current_directory=%s\a' \
    "$LAST_EXIT_CODE" \
    "$LAST_EXIT_CODE" \
    "$(__jolt_encode "$current_directory")"

  if [ -n "$__jolt_command_running" ]; then
    __jolt_update_prompt
    __jolt_command_running=""
  fi
}

__jolt_update_prompt() {
  # Save the original prompt
  __jolt_original_ps1="$PS1"
  PS1="%{$(__jolt_prompt_started)%}$PS1%{$(__jolt_prompt_finished)%}"
}

__jolt_prompt_started() {
  # OSC 133;A: a fresh line and the start of the prompt.
  # It goes first, because its fresh line can move the cursor, and prompt_started must see the final position.
  # redraw=1: zsh redraws the whole prompt after a resize, so the terminal keeps the prompt rows in place and clears them.
  builtin printf '\e]133;A;redraw=1\a\e]1341;prompt_started\a'
}

__jolt_prompt_finished() {
  # OSC 133;B: the end of the prompt and the start of the user input.
  builtin printf '\e]1341;prompt_finished\a\e]133;B\a'
}

builtin autoload -Uz add-zsh-hook
add-zsh-hook preexec __jolt_command_preexec
add-zsh-hook precmd __jolt_command_precmd
builtin unset JOLT_ZSH_DIR
