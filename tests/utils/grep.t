$ grep -n o
< foo
< bar
< boo
> 1:foo
> 3:boo
$ grep -E '^(a|b)+$'
< abba
< abc
< b
> abba
> b
$ grep -c -v x
< x
< y
< z
> 2
$ grep -i -o 'b[a-z]'
< aBc Bd
> Bc
> Bd
$ grep -w is
< this is it
< island
> this is it
$ grep -F a.c
< abc
< a.c
> a.c
$ grep nomatch
< hello
? 1
$ grep -A1 b
< a
< b
< c
< d
> b
> c
$ grep -e one -e two
< one
< three
< two
> one
> two
$ grep 'x\{2\}'
< x
< xx
> xx
