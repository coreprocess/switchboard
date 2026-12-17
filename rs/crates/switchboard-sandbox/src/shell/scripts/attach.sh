# Starts the command unless an earlier call did, then waits up to $wait_ms for its end.
# Expects: dir, session, supervise, run, wait_ms, limit.
if mkdir "$dir/started" 2>/dev/null; then
  # Its output goes to a file, so that this call can return while the command, or what it left behind, still runs
  setsid /bin/bash -c "$supervise" bash "$dir" "$session" "$run" </dev/null >"$dir/output" 2>&1 &
elif [ ! -d "$dir/started" ]; then
  echo "no command can be started in $dir" >&2
  exit 1
fi

give_up=$((${EPOCHREALTIME//[.,]/} + wait_ms * 1000))
pause=0.02
state=running
while [ ! -e "$dir/exit" ]; do
  leader=$(cat "$dir/pid" 2>/dev/null)
  if [ -n "$leader" ] && ! kill -0 "$leader" 2>/dev/null && [ ! -e "$dir/exit" ]; then
    state=lost
    break
  fi
  if [ "${EPOCHREALTIME//[.,]/}" -ge "$give_up" ]; then
    break
  fi
  sleep "$pause"
  pause=0.1
done
if [ -e "$dir/exit" ]; then
  state=done
  forget_group
fi
report "$state"
