# The leader of the command's process group: outlives the command's own shell, whatever ends it, and records its
# exit code. Arguments: directory of the command, directory of the shell session, script of the command's shell.
exec 3>&2 2>/dev/null
echo $$ >"$1/pid"
if [ -e "$2/env" ]; then
  # The saved variables replace the sandbox's own, so that a variable that was unset stays unset
  env -i /bin/bash -c "$3" bash "$1" "$2" 2>&3 3>&-
else
  /bin/bash -c "$3" bash "$1" "$2" 2>&3 3>&-
fi
# Only a code that was written counts: on a full disk there is none, and the command is reported as lost
echo $? >"$1/exit.new" && /bin/mv "$1/exit.new" "$1/exit"
