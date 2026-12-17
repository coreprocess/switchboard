# Ends everything the session's commands left running and forgets its state. Expects: session.
leaders=()
for file in "$session"/*/pid; do
  [ -s "$file" ] && leaders+=("$(<"$file")")
done
[ ${#leaders[@]} -gt 0 ] && stop_groups "${leaders[@]}"
rm -f "$session"/*/pid "$session/env" "$session/cwd"
