$ sed s/o/0/g
< foo boo
> f00 b00
$ sed -n 2p
< a
< b
< c
> b
$ sed '2,3d'
< 1
< 2
< 3
< 4
> 1
> 4
$ sed -E 's/([a-z]+) ([a-z]+)/\2 \1/'
< hello world
> world hello
$ sed '/^#/d;s/=/ is /'
< # comment
< a=1
> a is 1
$ sed -n '$p'
< x
< y
> y
$ sed '1i header'
< body
> header
> body
$ sed 'a appended'
< one
> one
> appended
$ sed = 
< a
< b
> 1
> a
> 2
> b
$ sed 'y/abc/xyz/'
< aabbcc
> xxyyzz
$ sed -n '/start/,/end/p'
< x
< start
< in
< end
< y
> start
> in
> end
$ sed '$!N;s/\n/ /'
< a
< b
< c
< d
> a b
> c d
$ sed -n 'h;n;G;p'
< 1
< 2
< 3
< 4
> 2
> 1
> 4
> 3
$ sed 's/x/X/2'
< xxx
> xXx
$ sed 3q
< 1
< 2
< 3
< 4
> 1
> 2
> 3
$ sed ':a;s/^\(x*\)y/\1x/;ta'
< xyyy
> xxxx
$ sed -n '0~2p'
< 1
< 2
< 3
< 4
> 2
> 4
$ sed 's/.*/[&]/'
< hi
> [hi]
$ sed '2c changed'
< a
< b
< c
> a
> changed
> c
$ sed -n l
< tab	end
> tab\tend$
