path=/usr/local/lib/file.tar.gz
echo "${path##*/}"
echo "${path#*/}"
echo "${path%.*}"
echo "${path%%.*}"
echo "${#path}"
echo "${path/lib/LIB}"
echo "${path//l/L}"
echo "${path:5:5}"
echo "${path: -6}"
unset u
echo "${u:-default}" "${u-unset}" "[${u:+alt}]"
empty=
echo "[${empty:-d}]" "[${empty-d}]" "[${empty:+a}]"
echo "${u:=assigned}" "$u"
echo "${#}" "${1:-none}"
echo `echo backquotes` "$(echo $(echo nested))"
n=7
echo $((n * 6)) $(( (n + 1) % 3 ))
v="a   b"
echo $v
echo "$v"
echo ~ | grep -c /
