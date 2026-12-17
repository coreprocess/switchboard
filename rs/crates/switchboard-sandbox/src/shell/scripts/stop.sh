# Ends the command. Expects: dir, limit.
state=killed
# It is missing when the command was given up before it got here
mkdir -p "$dir"
if [ -e "$dir/exit" ]; then
  state=done
elif ! mkdir "$dir/started" 2>/dev/null; then
  for _ in {1..20}; do
    [ -s "$dir/pid" ] && break
    sleep 0.05
  done
  [ -s "$dir/pid" ] && stop_groups "$(<"$dir/pid")"
fi
# When the directory was made just now, a start that is still on its way finds it and starts nothing
report "$state"
