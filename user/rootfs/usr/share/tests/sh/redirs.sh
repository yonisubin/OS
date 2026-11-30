cd /tmp
echo out > r.txt
echo err 2>&1 >> r.txt
cat < r.txt
{ echo a; echo b; } > g.txt
cat g.txt
for i in 1 2 3; do echo $i; done > loop.txt
wc -l < loop.txt
if true; then echo inif; fi | tr a-z A-Z
ls /nonexistent 2>/dev/null || echo "ls failed quietly"
exec 3>fd3.txt
echo "via fd 3" >&3
exec 3>&-
cat fd3.txt
rm -f r.txt g.txt loop.txt fd3.txt
