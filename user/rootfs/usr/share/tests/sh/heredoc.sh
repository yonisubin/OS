name=Rux32
cat <<EOF2
Hello from $name
sum: $((2 + 3))
cmd: $(echo sub)
literal \$name
EOF2
cat <<'EOF2'
no $expansion here
EOF2
cat <<-EOF2
	tabs are stripped
		even two
	EOF2
tr a-z A-Z <<<"here string $name"
while read line; do echo "got: $line"; done <<EOF2
first
second
EOF2
