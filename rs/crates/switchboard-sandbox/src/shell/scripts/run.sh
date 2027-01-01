# Runs the command in the state the session's last command left, and saves the new state.
# Arguments: directory of the command, directory of the shell session.
_switchboard_dir=$1 _switchboard_session=$2
set --

# Commands of one session may overlap. They are numbered in the order they began, and one never replaces the state of a
# later one, whichever ends first.
_switchboard_number=$(
  exec 9>"$_switchboard_session/lock" && /usr/bin/flock 9
  number=0
  [ -e "$_switchboard_session/number" ] && number=$(<"$_switchboard_session/number")
  echo $((number + 1)) >"$_switchboard_session/number.new" &&
    /bin/mv "$_switchboard_session/number.new" "$_switchboard_session/number"
  echo $((number + 1))
)

# The state is one file, so that nobody reads the variables of one command with the directory of another: a line with the
# number and the working directory, then the variables. A subshell, in which the command's own options and traps end.
# A state that could not be written whole, as on a full disk, does not replace the one there is.
_switchboard_save() (
  set +euxC
  exec 9>"$_switchboard_session/lock" && /usr/bin/flock 9
  _switchboard_saved=0
  [ -e "$_switchboard_session/env" ] && read -r _switchboard_line <"$_switchboard_session/env" &&
    _switchboard_saved=${_switchboard_line%% *}
  [ "$_switchboard_saved" -gt "$_switchboard_number" ] && return
  {
    printf '%s %q\n' "$_switchboard_number" "$PWD"
    export -p
  } >"$_switchboard_session/env.new" &&
    /bin/mv "$_switchboard_session/env.new" "$_switchboard_session/env"
)

if [ -e "$_switchboard_session/env" ]; then
  _switchboard_state=$(<"$_switchboard_session/env")
  _switchboard_line=${_switchboard_state%%$'\n'*}
  eval "_switchboard_cwd=${_switchboard_line#* }"
  cd -- "$_switchboard_cwd" 2>/dev/null
  _switchboard_status=$?
  eval "${_switchboard_state#*$'\n'}" 2>/dev/null
  if [ "$_switchboard_status" -ne 0 ]; then
    cd /workspace
    echo "[the working directory $_switchboard_cwd no longer exists; now in /workspace]"
  fi
fi

# `exit` in the command ends this shell. The braces keep the saving out of the output of a command with `set -x`.
trap '{ _switchboard_save; } 2>/dev/null' EXIT
eval "$(<"$_switchboard_dir/command")"
{ _switchboard_status=$?; set +eux; } 2>/dev/null
# Again here, because the command may have set its own trap
_switchboard_save
exit "$_switchboard_status"
