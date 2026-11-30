alias hi='echo hi there'
hi
type hi
unalias hi
type cd
printf '%s=%d|%5s|%-5s|%05d|%x|%c\n' n 42 ab cd 7 255 xyz
printf '%s\n' a b c
printf 'pct %% %.2s\n' abcdef
echo -e 'tab\there' 
echo -n no-newline; echo
[ 3 -lt 5 ] && echo "3 < 5"
test -d / && echo "root is a dir"
[ abc = abc -a 1 -eq 1 ] && echo "and works"
eval 'x=from-eval'; echo $x
while getopts "ab:c" opt -a -b value -c rest; do
  echo "opt $opt ${OPTARG:-}"
  OPTARG=
done
trap 'echo caught USR1' USR1
kill -USR1 $$
echo after signal
trap 'echo bye' EXIT
set -e
false || echo "false is fine in ||"
if false; then :; fi
echo "still running"
