$ sort
< b
< a
< c
> a
> b
> c
$ sort -n -r
< 10
< 9
< 100
> 100
> 10
> 9
$ sort -t: -k2,2n
< x:3
< y:1
< z:2
> y:1
> z:2
> x:3
$ sort -u
< b
< a
< b
> a
> b
$ sort -h
< 1M
< 2K
< 3
> 3
> 2K
> 1M
$ sort -V
< v1.10
< v1.9
< v1.2
> v1.2
> v1.9
> v1.10
$ uniq -c
< a
< a
< b
>       2 a
>       1 b
$ uniq -d
< a
< a
< b
> a
$ head -n 2
< 1
< 2
< 3
> 1
> 2
$ head -c 3
< ab
< cd
> ab
$ tail -n 2
< 1
< 2
< 3
> 2
> 3
$ tail -n +2
< 1
< 2
< 3
> 2
> 3
$ cut -d: -f1,3
< a:b:c
> a:c
$ cut -c2-3
< hello
> el
$ tr a-z A-Z
< hello
> HELLO
$ tr -d '[:digit:]'
< a1b2c3
> abc
$ tr -s ' '
< a   b    c
> a b c
$ tr -cd 'a-z\n'
< H3ll0 w0rld
> llwrld
$ tac
< 1
< 2
> 2
> 1
$ rev
< abc
> cba
$ nl
< a
<
< b
>      1	a
>        
>      2	b
$ fold -w 4
< abcdefghij
> abcd
> efgh
> ij
$ expand -t 4
< a	b
> a   b
$ paste -s -d,
< a
< b
< c
> a,b,c
$ base64
< hello
> aGVsbG8K
$ base64 -d
< aGVsbG8K
> hello
$ hashsum
< abc
> edeaaff3f1774ad2888673770c6d64097e391bc362d7d6fb34982ddf0efd18cb  -
$ hashsum --algo=sha224
< abc
> f5c93b6f06f7c56d7ea720c121e3b1fb6730e5cf5f18d776bf0f2d88  -
$ hashsum --algo=sha384
< abc
> e8d1420b4ff41c3f12186d894a99e1c4aa681da79c47007e9dadecd9ecb0482ee1e224510e7484078c0289f34396b9c3  -
$ hashsum --algo=sha512
< abc
> 4f285d0c0cc77286d8731798b7aae2639e28270d4166f40d769cbbdca5230714d848483d364e2f39fe6cb9083c15229b39a33615ebc6d57605f7c43f6906739d  -
$ cksum
< 123456789
> 1552147931 10
$ factor 60 97
> 60: 2 2 3 5
> 97: 97
$ expr 3 + 4 '*' 2
> 11
$ expr length hello
> 5
$ expr abc123 : '[a-z]*'
> 3
$ expr 1 = 2
> 0
? 1
$ od -c
< ab
> 0000000   a   b  \n
> 0000003
$ xxd
< hello
> 00000000: 6865 6c6c 6f0a                           hello.
$ xxd -p
< AB
> 41420a
$ strings -n 3
< ab
< abcd
> abcd
$ column -t
< a bb ccc
< dddd e f
> a     bb  ccc
> dddd  e   f
$ fmt -w 10
< one two three four five
> one two
> three four
> five
$ cal 2 2024
>    February 2024
> Su Mo Tu We Th Fr Sa
>              1  2  3
>  4  5  6  7  8  9 10
> 11 12 13 14 15 16 17
> 18 19 20 21 22 23 24
> 25 26 27 28 29
>
