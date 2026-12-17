# Ends the process groups with these leaders, the hard way after two seconds.
stop_groups() {
  local group alive
  for group; do kill -TERM -- "-$group"; done
  for _ in {1..20}; do
    alive=
    for group; do kill -0 -- "-$group" && alive=yes; done
    [ -z "$alive" ] && return
    sleep 0.1
  done
  for group; do kill -KILL -- "-$group"; done
} 2>/dev/null

# Prints the state, the exit code (or -) and the size of the output, then the output, or its head and its tail when
# it is larger than $limit. Base64 keeps bytes that are no text intact on their way through the provider.
report() {
  local code=- size
  [ "$1" = done ] && code=$(<"$dir/exit")
  [ "$1" = running ] && echo running && return
  [ -e "$dir/output" ] || : >"$dir/output"
  size=$(stat -c %s "$dir/output")
  echo "$1 $code $size"
  if [ "$size" -le "$limit" ]; then
    head -c "$size" "$dir/output" | base64 -w0
    echo
  else
    head -c $((limit / 2)) "$dir/output" | base64 -w0
    echo
    head -c "$size" "$dir/output" | tail -c $((limit / 2)) | base64 -w0
  fi
  echo
}

# Forgets the process group when nothing of it is left: its number may be given to another one.
forget_group() {
  local leader
  leader=$(cat "$dir/pid") || return
  for _ in {1..20}; do
    kill -0 "$leader" || break
    sleep 0.01
  done
  kill -0 -- "-$leader" || rm -f "$dir/pid"
} 2>/dev/null
