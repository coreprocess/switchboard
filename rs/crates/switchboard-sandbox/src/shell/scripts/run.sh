# Runs the command in the state the session's last command left, and saves the new state.
# Arguments: directory of the command, directory of the shell session.
_switchboard_dir=$1 _switchboard_session=$2
set --

_switchboard_save() {
  export -p >"$_switchboard_session/env.new"
  printf '%s' "$PWD" >"$_switchboard_session/cwd"
  /bin/mv "$_switchboard_session/env.new" "$_switchboard_session/env"
}

if [ -e "$_switchboard_session/env" ]; then
  _switchboard_cwd=$(<"$_switchboard_session/cwd")
  cd -- "$_switchboard_cwd" 2>/dev/null
  _switchboard_status=$?
  . "$_switchboard_session/env" 2>/dev/null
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
