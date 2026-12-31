# Runs the command without a file of its own, for a sandbox whose disk is full: no session, and what it writes comes
# back with this call. Expects: command, seconds, limit.
#
# The command is the leader of a process group of its own, so that what it leaves running can be ended: that would
# hold its output open. Its exit code leaves the pipe through descriptor 6, and the output through descriptor 3.
SECONDS=0
answer=$(
  exec 3>&1
  code=$(
    {
      {
        setsid timeout -s KILL "$seconds" /bin/bash -c "$command" </dev/null 2>&1 3>&- 6>&- &
        wait $!
        echo $? >&6
        stop_groups $!
      } 2>/dev/null | {
        head -c "$limit" | base64 -w0
        echo
        wc -c
      } >&3 6>&-
    } 6>&1
  )
  echo "$code"
)
{
  read -r shown
  read -r rest
  read -r code
} < <(printf '%s\n' "$answer")

# What `timeout` reports when it killed the command: 137 from GNU, 124 from uutils
state=done
if [ "$SECONDS" -ge "$seconds" ] && { [ "$code" = 137 ] || [ "$code" = 124 ]; }; then
  state=killed code=-
fi
padding=${shown##*[!=]}
echo "$state $code $((${#shown} / 4 * 3 - ${#padding} + rest)) $(disk)"
echo "$shown"
echo
