for x in apple banana cherry 42 "a b" ''; do
  case $x in
    a*) echo "$x: starts with a" ;;
    banana|cherry) echo "$x: fruit" ;;
    [0-9]*) echo "$x: number" ;;
    "") echo "empty" ;;
    *) echo "$x: other" ;;
  esac
done
case "*" in '*') echo "literal star" ;; esac
case x in (x) echo "paren pattern";; esac
