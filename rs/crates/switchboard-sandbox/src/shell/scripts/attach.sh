# Starts the command unless an earlier call did, then waits up to $wait_ms for its end.
# Expects: dir, session, supervise, run, wait_ms, limit, keep_min.

# Removes what the commands of every session left that ended more than $keep_min minutes ago: nothing is kept for
# ever. A directory stays while anything of its command still runs, and a killed command has no exit code, so the
# process group decides.
tidy() {
  local old leader
  while IFS= read -r -d '' old; do
    leader=$(cat "$old/pid" 2>/dev/null)
    [ -n "$leader" ] && kill -0 -- "-$leader" 2>/dev/null && continue
    rm -rf -- "$old"
  done < <(find "$root" -mindepth 2 -maxdepth 2 -type d -mmin "+$keep_min" -print0 2>/dev/null)
}

if [ ! -d "$dir/started" ] && disk_is_full; then
  # Nothing is started: a command here needs files, and the caller has a way to run it without them
  echo full
  exit 0
fi
if mkdir "$dir/started" 2>/dev/null; then
  # Its output goes to a file, so that this call can return while the command, or what it left behind, still runs
  setsid /bin/bash -c "$supervise" bash "$dir" "$session" "$run" </dev/null >"$dir/output" 2>&1 &
  tidy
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
