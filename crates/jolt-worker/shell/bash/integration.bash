# Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
# Modified by the Jolt authors: copied from plugins/terminal/resources/shell-integrations/bash/bash-integration.bash.

if [ -n "$JOLT_LOGIN_SHELL" ]; then
  unset JOLT_LOGIN_SHELL

  #       When bash is invoked as an interactive login shell, or as a  non-interac-
  #       tive  shell with the --login option, it first reads and executes commands
  #       from the file /etc/profile, if that  file  exists.   After  reading  that
  #       file,  it  looks  for  ~/.bash_profile, ~/.bash_login, and ~/.profile, in
  #       that order, and reads and executes  commands  from  the  first  one  that
  #       exists  and  is  readable.

  if [ -f /etc/profile ]; then
     source /etc/profile
  fi

  if [ -f ~/.bash_profile ]; then
    source ~/.bash_profile
  else
    if [ -f ~/.bash_login ]; then
      source ~/.bash_login
    else
      if [ -f ~/.profile ]; then
        source ~/.profile
      fi
    fi
  fi
else
  if [ -f ~/.bashrc ]; then
    source ~/.bashrc
  fi
fi

function __jolt_disable_posix() {
  if shopt -qo posix
  then
    set +o posix
    __jolt_restore_posix_flag=1
  fi
}

function __jolt_restore_posix() {
  if [ -n "${__jolt_restore_posix_flag-}" ]
  then
    set -o posix
    unset __jolt_restore_posix_flag
  fi
}

# mappings for Ctrl-left-arrow and Ctrl-right-arrow for word moving
bind '"\e\e[C":forward-word'
bind '"\e\e[D": backward-word'
bind '"\e\O[C":forward-word'
bind '"\e\O[D": backward-word'

# Disable posix for the rest of the script
__jolt_disable_posix

JOLT_BASH_DIR="$(dirname "${BASH_SOURCE[0]}")"
if [ -r "${JOLT_BASH_DIR}/blocks.bash" ]; then
  source "${JOLT_BASH_DIR}/blocks.bash"
fi
unset JOLT_BASH_DIR

# Should be the last lines!
__jolt_restore_posix
unset -f __jolt_disable_posix
unset -f __jolt_restore_posix
