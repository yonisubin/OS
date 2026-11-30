$ awk '{ print $2 }'
< a b c
< d e f
> b
> e
$ awk -F: '$3 > 10 { print $1 }'
< root:x:0
< user:x:1000
> user
$ awk '{ s += $1 } END { print s, NR, s/NR }'
< 1
< 2
< 4
> 7 3 2.33333
$ awk 'BEGIN { printf "%5.2f|%-4s|%d|%c|%x\n", 3.14159, "ab", 42.9, 65, 255 }'
>  3.14|ab  |42|A|ff
$ awk '{ n[$1]++ } END { for (k in n) print k, n[k] }'
< b
< a
< b
> a 1
> b 2
$ awk 'NR==2, NR==3'
< 1
< 2
< 3
< 4
> 2
> 3
$ awk '/^#/ { next } { print NR": "$0 }'
< # skip
< keep
> 2: keep
$ awk '{ $2 = "X"; print; print NF }'
< a b c
> a X c
> 3
$ awk 'BEGIN { OFS="-" } { $1 = $1; print }'
< a b c
> a-b-c
$ awk 'function fact(n) { return n <= 1 ? 1 : n * fact(n - 1) } BEGIN { print fact(10) }'
> 3628800
$ awk '{ gsub(/o/, "0"); sub(/l+/, "L"); print }'
< hello world
> heL0 w0rld
$ awk '{ print length($0), toupper(substr($0, 2, 3)), index($0, "lo") }'
< hello
> 5 ELL 4
$ awk 'BEGIN { n = split("a:b:c", p, ":"); print n, p[3]; if (match("foobar", /ob+/)) print RSTART, RLENGTH }'
> 3 c
> 3 2
$ awk 'BEGIN { x = "10"; y = 9; print (x > y), ("10" > "9"), 1e3, 0.1 + 0.2, 2^10, -3 % 2 }'
> 0 0 1000 0.3 1024 -1
$ awk -v n=3 'BEGIN { while (i < n) { i++; if (i == 2) continue; print i } }'
> 1
> 3
$ awk '{ a[NR] = $0 } END { for (i = NR; i > 0; i--) print a[i] }'
< x
< y
< z
> z
> y
> x
$ awk 'BEGIN { s = sprintf("%03d-%s", 7, "z"); print s; print int(-3.7), int("12abc") }'
> 007-z
> -3 12
$ awk '$1 ~ /^[0-9]+$/ && $2 !~ /x/'
< 12 ab
< 12 xy
< ab cd
> 12 ab
$ awk 'BEGIN { if (!("k" in a)) print "absent"; a["k"]; if ("k" in a) print "present"; delete a["k"]; print length(a) }'
> absent
> present
> 0
$ awk 'END { print $0, NF }'
< one two
< last line here
> last line here 3
$ awk '{ print > "/dev/stdout" } NR == 1 { exit 3 }'
< a
< b
> a
? 3
