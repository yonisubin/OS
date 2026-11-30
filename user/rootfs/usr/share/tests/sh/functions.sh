greet() {
  echo "hello $1 ($#)"
}
greet world
greet "a b" c
x=global
f() {
  local x=inner
  echo "in f: $x"
  g
  return 3
  echo unreachable
}
g() { echo "in g: $x"; }
f
echo "status $? x=$x"
function fact {
  if [ "$1" -le 1 ]; then echo 1; return; fi
  echo $(( $1 * $(fact $(( $1 - 1 ))) ))
}
echo "5! = $(fact 5)"
count() { echo $#; }
count "$@"
set -- one "two three" four
count "$@"
count $@
for a in "$@"; do echo "[$a]"; done
